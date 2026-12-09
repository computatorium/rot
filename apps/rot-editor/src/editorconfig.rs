use std::path::Path;

use ec4rs::property::{
    Charset as EcCharset, EndOfLine, FinalNewline, IndentSize, IndentStyle, TabWidth,
    TrimTrailingWs,
};

use crate::encoding::Charset;
use crate::file::Eol;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    pub insert_spaces: Option<bool>,
    pub tab_width: Option<u8>,
    pub eol: Option<Eol>,
    pub charset: Option<Charset>,
    pub trim: Option<bool>,
    pub final_newline: Option<bool>,
}

pub fn rules(path: &Path) -> Rules {
    let Ok(mut props) = ec4rs::properties_of(path) else {
        return Rules::default();
    };
    props.use_fallbacks();
    let style = props.get::<IndentStyle>().ok();
    let size = match props.get::<IndentSize>() {
        Ok(IndentSize::Value(n)) => Some(n),
        _ => match props.get::<TabWidth>() {
            Ok(TabWidth::Value(n)) => Some(n),
            _ => None,
        },
    };
    let eol = props.get::<EndOfLine>().ok().map(|e| match e {
        EndOfLine::Lf => Eol::Lf,
        EndOfLine::CrLf => Eol::CrLf,
        EndOfLine::Cr => Eol::Cr,
    });
    let charset = props.get::<EcCharset>().ok().and_then(|c| {
        let label = match c {
            EcCharset::Utf8 => "UTF-8",
            EcCharset::Utf8Bom => "UTF-8 with BOM",
            EcCharset::Latin1 => "windows-1252",
            EcCharset::Utf16Le => "UTF-16LE",
            EcCharset::Utf16Be => "UTF-16BE",
        };
        Charset::parse(label)
    });
    Rules {
        insert_spaces: style.map(|s| s == IndentStyle::Spaces),
        tab_width: size
            .and_then(|n| u8::try_from(n).ok())
            .filter(|n| (1..=16).contains(n)),
        eol,
        charset,
        trim: props
            .get::<TrimTrailingWs>()
            .ok()
            .map(|v| matches!(v, TrimTrailingWs::Value(true))),
        final_newline: props
            .get::<FinalNewline>()
            .ok()
            .map(|v| matches!(v, FinalNewline::Value(true))),
    }
}
