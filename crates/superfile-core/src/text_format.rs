#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Utf16LePlain,
    Utf16BePlain,
    Latin1,
    Gbk,
}

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Utf16Le => "UTF-16 LE BOM",
            Self::Utf16Be => "UTF-16 BE BOM",
            Self::Utf16LePlain => "UTF-16 LE",
            Self::Utf16BePlain => "UTF-16 BE",
            Self::Latin1 => "ISO-8859-1",
            Self::Gbk => "GBK",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    pub fn separator(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::Cr => "\r",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::CrLf => "CRLF",
            Self::Cr => "CR",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextFormat {
    pub encoding: Encoding,
    pub original_eol: Option<LineEnding>,
    pub mixed_eol: bool,
    pub rules: EditorRules,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EditorRules {
    pub encoding: Option<Encoding>,
    pub end_of_line: Option<LineEnding>,
    pub hard_tabs: Option<bool>,
    pub tab_width: Option<usize>,
    pub trim_trailing_whitespace: bool,
    pub insert_final_newline: Option<bool>,
}

impl TextFormat {
    pub fn detect_lines(&mut self, text: &str) {
        let mut endings = [false; 3];
        let mut bytes = text.bytes().peekable();
        while let Some(byte) = bytes.next() {
            match byte {
                b'\n' => endings[0] = true,
                b'\r' if bytes.next_if_eq(&b'\n').is_some() => endings[1] = true,
                b'\r' => endings[2] = true,
                _ => {}
            }
        }
        self.mixed_eol = endings.iter().filter(|found| **found).count() > 1;
        self.original_eol = match endings {
            [true, false, false] => Some(LineEnding::Lf),
            [false, true, false] => Some(LineEnding::CrLf),
            [false, false, true] => Some(LineEnding::Cr),
            _ => None,
        };
    }
}
