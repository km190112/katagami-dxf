//! 型紙 DXF の計算の本体。画面には依存しない。長さの単位は mm、画像の上では画素。

// 数でない値 (NaN) も「0 より大きくない」として断るため、否定の比較を使う
#![allow(clippy::neg_cmp_op_on_partial_ord)]

pub mod cut;
pub mod doc;
pub mod dxf;
pub mod fit;
pub mod geom;
pub mod input;
pub mod label;
pub mod output;
pub mod pattern;
pub mod pdf;
pub mod photo;
pub mod print;
pub mod raster;
pub mod rule;
pub mod store;
pub mod text;
pub mod view;
