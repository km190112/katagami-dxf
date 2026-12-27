//! ファイルを Windows のごみ箱へ移す。完全には消さない。

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

const FAILED: &str =
    "ごみ箱へ移せなかったので、ファイルは消していません。エクスプローラーで確かめてください。";

/// SHFILEOPSTRUCTW (64 ビット版の並び)
#[repr(C)]
struct FileOp {
    hwnd: isize,
    func: u32,
    from: *const u16,
    to: *const u16,
    flags: u16,
    aborted: i32,
    mappings: *const u16,
    title: *const u16,
}
const _: () = assert!(size_of::<FileOp>() == 56);

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHFileOperationW(op: *mut FileOp) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetDriveTypeW(root: *const u16) -> u32;
}

const FO_DELETE: u32 = 3;
const FOF_SILENT: u16 = 0x4;
const FOF_NOCONFIRMATION: u16 = 0x10;
const FOF_ALLOWUNDO: u16 = 0x40;
const FOF_NOERRORUI: u16 = 0x400;
/// ごみ箱に入らず完全に消える場合は、Windows に確かめさせる
const FOF_WANTNUKEWARNING: u16 = 0x4000;
const DRIVE_FIXED: u32 = 3;

pub fn move_to_trash(file: &Path) -> Result<(), String> {
    let full = std::path::absolute(file).map_err(|_| FAILED)?;
    // ごみ箱があるのはパソコンのドライブだけ。USB や共有フォルダでは完全に消えてしまう
    let root: Vec<u16> = match full.components().next() {
        Some(std::path::Component::Prefix(p)) => p.as_os_str().encode_wide().collect(),
        _ => return Err(FAILED.into()),
    };
    let root: Vec<u16> = root.into_iter().chain([u16::from(b'\\'), 0]).collect();
    // SAFETY: root は 0 で終わる文字列
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return Err("このフォルダのドライブにはごみ箱がないので、消していません。エクスプローラーで確かめてから消してください。".into());
    }
    shell_delete(&full)
}

fn shell_delete(full: &Path) -> Result<(), String> {
    // ファイル名の並びは、0 を 2 つ続けて終える
    let from: Vec<u16> = full.as_os_str().encode_wide().chain([0, 0]).collect();
    let mut op = FileOp {
        hwnd: 0,
        func: FO_DELETE,
        from: from.as_ptr(),
        to: std::ptr::null(),
        flags: FOF_ALLOWUNDO
            | FOF_NOCONFIRMATION
            | FOF_SILENT
            | FOF_NOERRORUI
            | FOF_WANTNUKEWARNING,
        aborted: 0,
        mappings: std::ptr::null(),
        title: std::ptr::null(),
    };
    // SAFETY: op の並びは SHFILEOPSTRUCTW と同じで、from は呼び出しの間生きている
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 || op.aborted != 0 {
        return Err(FAILED.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // 本物のごみ箱は汚さない。ないファイルを指して、呼び出しが失敗を返すことだけ確かめる
    #[test]
    fn ないファイルは_移せないと知らせる() {
        let file = std::env::temp_dir().join(format!("katagami-none-{}.dxf", std::process::id()));
        assert!(move_to_trash(&file).is_err());
    }
}
