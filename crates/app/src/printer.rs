//! Windows の印刷。小窓でプリンタを選び、PDF と同じ中身を、紙ごとの用紙と向きで等倍に刷る。
//!
//! unsafe はこのファイルだけに置く。印刷の小窓と GDI は Windows の API を直接呼ぶしかないため。
//! 取ったハンドルは、どれも Drop で返す。

use katagami_core::input::show;
use katagami_core::pdf;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{
    ERROR_CANCELLED, GetLastError, GlobalFree, HGLOBAL, HWND, POINT,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDCW, CreateICW, DEVMODEW, DIB_RGB_COLORS,
    DM_FORMNAME, DM_IN_BUFFER, DM_ORIENTATION, DM_OUT_BUFFER, DM_PAPERLENGTH, DM_PAPERSIZE,
    DM_PAPERWIDTH, DM_SCALE, DMORIENT_LANDSCAPE, DMORIENT_PORTRAIT, DMPAPER_A3, DMPAPER_A4,
    DMPAPER_USER, DeleteDC, GetDeviceCaps, HALFTONE, HDC, LOGPIXELSX, LOGPIXELSY, PHYSICALHEIGHT,
    PHYSICALOFFSETX, PHYSICALOFFSETY, PHYSICALWIDTH, ResetDCW, SRCCOPY, SetBrushOrgEx,
    SetStretchBltMode, StretchDIBits,
};
use windows_sys::Win32::Graphics::Printing::{
    ClosePrinter, DocumentPropertiesW, OpenPrinterW, PRINTER_HANDLE,
};
use windows_sys::Win32::Storage::Xps::{
    AbortDoc, DC_MAXEXTENT, DC_MINEXTENT, DC_PAPERS, DC_PAPERSIZE, DOCINFOW, DeviceCapabilitiesW,
    EndDoc, EndPage, StartDocW, StartPage,
};
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, DEVNAMES, PD_HIDEPRINTTOFILE, PD_NOPAGENUMS, PD_NOSELECTION,
    PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGW, PrintDlgW,
};

/// 刷る細かさの下限と上限 (dpi)
const DPI: (i32, i32) = (300, 600);
/// 一度に画像にする大きさ (画素)。大きい紙でもメモリを使いすぎない
const TILE: (u16, u16) = (8192, 1024);
/// 用紙の大きさが違っていても、同じとみなす幅 (mm)
const SAME: f64 = 2.0;
pub const STOPPED: &str = "印刷をやめました。";
const FAILED: &str = "印刷できませんでした。プリンタの状態を確かめて、もう一度試してください。";

/// 選んだプリンタと、その設定。
pub struct Choice {
    device: Vec<u16>,
    mode: Mode,
}

/// DEVMODE。後ろにドライバごとの中身が続くので、まとまりで持つ。
#[derive(Clone)]
struct Mode(Vec<u64>);

impl Mode {
    fn new(bytes: usize) -> Mode {
        Mode(vec![0; bytes.max(size_of::<DEVMODEW>()).div_ceil(8)])
    }
    fn ptr(&self) -> *const DEVMODEW {
        self.0.as_ptr().cast()
    }
    fn mut_ptr(&mut self) -> *mut DEVMODEW {
        self.0.as_mut_ptr().cast()
    }
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain([0]).collect()
}

/// 用紙の呼び名。向きは付けない。
fn paper_words(paper: (f64, f64)) -> String {
    match standard(paper) {
        Some(DMPAPER_A4) => "A4".into(),
        Some(DMPAPER_A3) => "A3".into(),
        _ => format!("{} × {} mm", show(paper.0), show(paper.1)),
    }
}

/// プリンタが扱えない用紙があるときの文。
pub fn unsupported(paper: (f64, f64)) -> String {
    let other = match standard(paper) {
        Some(DMPAPER_A4) => "A3 ",
        Some(DMPAPER_A3) => "A4 ",
        _ => "A4 か A3 ",
    };
    format!(
        "このプリンタは {} に対応していません。紙を {other}に替えるか、別のプリンタを選んでください。",
        paper_words(paper)
    )
}

/// A4 と A3 は、決まった番号で指定する。
fn standard(paper: (f64, f64)) -> Option<u32> {
    let (short, long) = (paper.0.min(paper.1), paper.0.max(paper.1));
    let is = |w: f64, h: f64| (short - w).abs() < 0.01 && (long - h).abs() < 0.01;
    match () {
        _ if is(210.0, 297.0) => Some(DMPAPER_A4),
        _ if is(297.0, 420.0) => Some(DMPAPER_A3),
        _ => None,
    }
}

/// 用紙の指定のしかた。
enum Form {
    /// プリンタの用紙の一覧にある番号
    Listed(i16),
    /// 大きさ (0.1 mm。幅、長さ) で指定する
    Free(i16, i16),
}

/// プリンタが、その用紙を扱えると答えるか。扱えるなら、指定のしかた。
fn form(device: &[u16], paper: (f64, f64)) -> Option<Form> {
    let ask = |what, out: *mut u16| {
        // SAFETY: device は 0 で終わる。out は null か、答えの数だけの長さがある
        unsafe { DeviceCapabilitiesW(device.as_ptr(), null(), what, out, null()) }
    };
    let (short, long) = (paper.0.min(paper.1), paper.0.max(paper.1));
    let n = ask(DC_PAPERS, null_mut()).max(0) as usize;
    let (mut ids, mut sizes) = (vec![0u16; n], vec![POINT::default(); n]);
    if n > 0 {
        ask(DC_PAPERS, ids.as_mut_ptr());
        ask(DC_PAPERSIZE, sizes.as_mut_ptr().cast());
    }
    if let Some(id) = standard(paper) {
        return ids
            .iter()
            .any(|p| *p as u32 == id)
            .then_some(Form::Listed(id as i16));
    }
    // 一覧に同じ大きさがあれば、その番号を使う。大きさの指定を受け付けないドライバもある
    let same = |v: i32, mm: f64| (v as f64 / 10.0 - mm).abs() < 0.5;
    let listed = ids
        .iter()
        .zip(&sizes)
        .find(|(_, s)| same(s.x, short) && same(s.y, long));
    if let Some((id, _)) = listed {
        return Some(Form::Listed(*id as i16));
    }
    // 大きさは 0.1 mm 単位で、下の 16 ビットが幅、上が長さ
    let extent = |what| {
        let v = ask(what, null_mut());
        (v > 0).then(|| {
            (
                (v & 0xffff) as f64 / 10.0,
                ((v >> 16) & 0xffff) as f64 / 10.0,
            )
        })
    };
    let (min, max) = (extent(DC_MINEXTENT)?, extent(DC_MAXEXTENT)?);
    // DEVMODE の長さの欄は 3276.7 mm まで
    let fits = long <= 3276.7
        && short >= min.0 - SAME
        && short <= max.0 + SAME
        && long >= min.1 - SAME
        && long <= max.1 + SAME;
    fits.then(|| Form::Free((short * 10.0).round() as i16, (long * 10.0).round() as i16))
}

/// プリンタの設定の箱。閉じ忘れないようにする。
struct Printer(PRINTER_HANDLE);
impl Printer {
    fn open(device: &[u16]) -> Result<Printer, String> {
        let mut h = PRINTER_HANDLE::default();
        // SAFETY: device は 0 で終わる
        if unsafe { OpenPrinterW(device.as_ptr(), &mut h, null()) } == 0 {
            return Err("プリンタを開けませんでした。".into());
        }
        Ok(Printer(h))
    }
    /// `base` をドライバに確かめてもらった設定。`base` がなければ、そのプリンタの初期値。
    fn settle(&self, device: &[u16], base: Option<&Mode>) -> Result<Mode, String> {
        let fail = || "プリンタの設定を読めませんでした。".to_string();
        let call = |out: *mut DEVMODEW, input: *const DEVMODEW, mode: u32| {
            // SAFETY: out は、初めに訊いた大きさ以上の長さがある
            unsafe { DocumentPropertiesW(null_mut(), self.0, device.as_ptr(), out, input, mode) }
        };
        let size = call(null_mut(), null(), 0);
        if size <= 0 {
            return Err(fail());
        }
        let mut out = Mode::new(size as usize);
        let (input, mode) = match base {
            Some(b) => (b.ptr(), DM_IN_BUFFER | DM_OUT_BUFFER),
            None => (null(), DM_OUT_BUFFER),
        };
        (call(out.mut_ptr(), input, mode) == 1)
            .then_some(out)
            .ok_or_else(fail)
    }
}
impl Drop for Printer {
    fn drop(&mut self) {
        // SAFETY: open で取ったハンドル
        unsafe { ClosePrinter(self.0) };
    }
}

/// 選んだ設定のうち、用紙の大きさと向きを変える。拡大縮小は、等倍で刷るために 100% に戻す。
fn with_paper(base: &Mode, landscape: bool, form: Form) -> Mode {
    let mut m = base.clone();
    // SAFETY: m は DEVMODEW 以上の長さがあり、印刷の DEVMODE の形で使う
    unsafe {
        let d = &mut *m.mut_ptr();
        d.dmFields &= !(DM_PAPERLENGTH | DM_PAPERWIDTH | DM_FORMNAME);
        d.dmFields |= DM_PAPERSIZE | DM_ORIENTATION | DM_SCALE;
        let a = &mut d.Anonymous1.Anonymous1;
        a.dmOrientation = if landscape {
            DMORIENT_LANDSCAPE
        } else {
            DMORIENT_PORTRAIT
        } as i16;
        a.dmScale = 100;
        match form {
            Form::Listed(id) => a.dmPaperSize = id,
            Form::Free(width, length) => {
                a.dmPaperSize = DMPAPER_USER as i16;
                a.dmPaperWidth = width;
                a.dmPaperLength = length;
                d.dmFields |= DM_PAPERLENGTH | DM_PAPERWIDTH;
            }
        }
    }
    m
}

/// 印刷先。落とすと、刷り終えていない文書は取り消す。
struct Dc {
    hdc: HDC,
    open: bool,
}
impl Dc {
    fn caps(&self, what: u32) -> f64 {
        // SAFETY: hdc は生きている
        unsafe { GetDeviceCaps(self.hdc, what as i32) as f64 }
    }
    /// 紙全体の大きさ (mm)
    fn paper(&self) -> (f64, f64) {
        (
            self.caps(PHYSICALWIDTH) * 25.4 / self.caps(LOGPIXELSX),
            self.caps(PHYSICALHEIGHT) * 25.4 / self.caps(LOGPIXELSY),
        )
    }
}
impl Drop for Dc {
    fn drop(&mut self) {
        // SAFETY: hdc はこの型が作ったもので、ここで 1 回だけ返す
        unsafe {
            if self.open {
                AbortDoc(self.hdc);
            }
            DeleteDC(self.hdc);
        }
    }
}

/// その用紙の設定を作り、プリンタが本当にその大きさで刷るかを確かめる。
fn mode_for(printer: &Printer, choice: &Choice, paper: (f64, f64)) -> Result<Mode, String> {
    let form = form(&choice.device, paper).ok_or_else(|| unsupported(paper))?;
    let asked = with_paper(&choice.mode, paper.0 > paper.1, form);
    let mode = printer.settle(&choice.device, Some(&asked))?;
    // SAFETY: device は 0 で終わり、mode はドライバが返した設定
    let hdc = unsafe { CreateICW(null(), choice.device.as_ptr(), null(), mode.ptr()) };
    if hdc.is_null() {
        return Err(FAILED.into());
    }
    let got = Dc { hdc, open: false }.paper();
    // 勝手に縮めたり、別の紙にしたりしない
    if (got.0 - paper.0).abs() > SAME || (got.1 - paper.1).abs() > SAME {
        return Err(unsupported(paper));
    }
    Ok(mode)
}

fn why_stopped() -> String {
    // SAFETY: 直前の呼び出しの結果を読むだけ
    let code = unsafe { GetLastError() };
    if code == ERROR_CANCELLED {
        STOPPED.into()
    } else {
        FAILED.into()
    }
}

/// `bytes` (PDF) を、`papers` の用紙と向きで 1 ページずつ刷る。`output` は、ファイルに書き出すときの名前。
pub fn print(
    choice: &Choice,
    bytes: &[u8],
    papers: &[(f64, f64)],
    name: &str,
    output: Option<&Path>,
) -> Result<(), String> {
    let printer = Printer::open(&choice.device)?;
    // 刷り始める前に、全部の用紙を確かめる
    let modes = papers
        .iter()
        .map(|p| mode_for(&printer, choice, *p))
        .collect::<Result<Vec<_>, _>>()?;
    let first = modes.first().ok_or("紙がありません。")?;
    // SAFETY: device は 0 で終わり、first はドライバが返した設定
    let hdc = unsafe { CreateDCW(null(), choice.device.as_ptr(), null(), first.ptr()) };
    if hdc.is_null() {
        return Err(FAILED.into());
    }
    let mut dc = Dc { hdc, open: false };
    let title = wide(name.as_ref());
    let file = output.map(|f| wide(f.as_os_str()));
    let info = DOCINFOW {
        cbSize: size_of::<DOCINFOW>() as i32,
        lpszDocName: title.as_ptr(),
        lpszOutput: file.as_ref().map_or(null(), |f| f.as_ptr()),
        lpszDatatype: null(),
        fwType: 0,
    };
    // SAFETY: info の指す文字列は、この呼び出しの間ある
    if unsafe { StartDocW(dc.hdc, &info) } <= 0 {
        return Err(why_stopped());
    }
    dc.open = true;
    for (page, mode) in modes.iter().enumerate() {
        // SAFETY: ページの切れ目で呼ぶ
        if unsafe { ResetDCW(dc.hdc, mode.ptr()) }.is_null() || unsafe { StartPage(dc.hdc) } <= 0 {
            return Err(why_stopped());
        }
        draw(&dc, bytes, page)?;
        // SAFETY: StartPage の後
        if unsafe { EndPage(dc.hdc) } <= 0 {
            return Err(why_stopped());
        }
    }
    // SAFETY: StartDocW の後
    if unsafe { EndDoc(dc.hdc) } <= 0 {
        return Err(why_stopped());
    }
    dc.open = false;
    Ok(())
}

/// 1 ページを画像にして送る。紙の左上は、刷れない端の分だけ左上にある。
fn draw(dc: &Dc, bytes: &[u8], page: usize) -> Result<(), String> {
    let (lx, ly) = (dc.caps(LOGPIXELSX), dc.caps(LOGPIXELSY));
    let (ox, oy) = (dc.caps(PHYSICALOFFSETX), dc.caps(PHYSICALOFFSETY));
    let dpi = (lx.max(ly) as i32).clamp(DPI.0, DPI.1) as f64;
    // SAFETY: hdc は生きている
    unsafe {
        SetStretchBltMode(dc.hdc, HALFTONE);
        SetBrushOrgEx(dc.hdc, 0, 0, null_mut());
    }
    pdf::tiles(bytes, page, dpi, TILE, |(x, y), pic| {
        let (w, h) = (pic.w() as usize, pic.h() as usize);
        // 行は 4 バイトの区切りにそろえる
        let row = (w * 3).div_ceil(4) * 4;
        let mut bits = vec![0u8; row * h];
        for (line, px) in bits.chunks_mut(row).zip(pic.px().chunks(w)) {
            for (to, p) in line.as_chunks_mut::<3>().0.iter_mut().zip(px) {
                *to = [p[2], p[1], p[0]];
            }
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                // 負の高さは、上の行から並ぶ
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 24,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        // 端を画素の位置で丸めて、区切りの継ぎ目を作らない
        let to = |v: u32, per: f64| (v as f64 * per / dpi).round() as i32;
        let (left, top) = (to(x, lx), to(y, ly));
        let (right, bottom) = (to(x + w as u32, lx), to(y + h as u32, ly));
        // SAFETY: bits は info の通りの長さがある
        let sent = unsafe {
            StretchDIBits(
                dc.hdc,
                left - ox as i32,
                top - oy as i32,
                right - left,
                bottom - top,
                0,
                0,
                w as i32,
                h as i32,
                bits.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            )
        };
        // 0 と -1 が失敗
        if sent == 0 || sent == -1 {
            return Err(FAILED.into());
        }
        Ok(())
    })
}

/// Windows が確保した領域の中身を写して、返す。
fn take<T>(h: HGLOBAL, read: impl FnOnce(*const u8, usize) -> T) -> Option<T> {
    if h.is_null() {
        return None;
    }
    // SAFETY: h は PrintDlgW が確保した領域で、ここで返す
    unsafe {
        let p = GlobalLock(h);
        let out = (!p.is_null()).then(|| read(p.cast(), GlobalSize(h)));
        GlobalUnlock(h);
        GlobalFree(h);
        out
    }
}

/// 印刷の小窓を出す。やめたら None。小窓が閉じるまで戻らないので、画面とは別のスレッドで呼ぶ。
pub fn choose(owner: isize) -> Result<Option<Choice>, String> {
    let mut d = PRINTDLGW {
        lStructSize: size_of::<PRINTDLGW>() as u32,
        hwndOwner: owner as HWND,
        Flags: PD_NOPAGENUMS | PD_NOSELECTION | PD_HIDEPRINTTOFILE | PD_USEDEVMODECOPIESANDCOLLATE,
        nCopies: 1,
        ..Default::default()
    };
    // SAFETY: d は大きさを入れてある
    if unsafe { PrintDlgW(&mut d) } == 0 {
        // SAFETY: 直前の呼び出しの結果を読むだけ
        return match unsafe { CommDlgExtendedError() } {
            0 => Ok(None),
            _ => Err("印刷の小窓を開けませんでした。プリンタがあるか確かめてください。".into()),
        };
    }
    let mode = take(d.hDevMode, |p, n| {
        let mut m = Mode::new(n);
        // SAFETY: m は n バイト以上ある
        unsafe { std::ptr::copy_nonoverlapping(p, m.0.as_mut_ptr().cast::<u8>(), n) };
        m
    });
    let device = take(d.hDevNames, |p, _| {
        // SAFETY: DEVNAMES の後ろに、0 で終わる文字列が続く。位置は文字の数
        unsafe {
            let names = p.cast::<DEVNAMES>().read_unaligned();
            let start = p.cast::<u16>().add(names.wDeviceOffset as usize);
            let len = (0..).take_while(|i| *start.add(*i) != 0).count();
            std::slice::from_raw_parts(start, len + 1).to_vec()
        }
    });
    match (device, mode) {
        (Some(device), Some(mode)) => Ok(Some(Choice { device, mode })),
        _ => Err("印刷の小窓の答えを読めませんでした。".into()),
    }
}

/// 小窓を出さずに、名前のプリンタをその初期値で使う。
#[cfg(test)]
pub fn named(device: &str) -> Result<Choice, String> {
    let device = wide(device.as_ref());
    let mode = Printer::open(&device)?.settle(&device, None)?;
    Ok(Choice { device, mode })
}

#[cfg(test)]
mod tests;
