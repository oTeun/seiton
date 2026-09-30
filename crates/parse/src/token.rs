// Port of habari v0.1.12 (https://github.com/5rahim/habari), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Token type (port of `token.go` / `token_helper.go`).

use crate::keyword::{KeywordCategory, KeywordKind};
use crate::metadata::MetadataCategory;
use crate::utils::normalize;

/// Identity of a token (habari uses a UUID; a per-parse counter is enough).
pub(crate) type TokId = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenCategory {
    /// Stand-in for Go's nil `*token`: never equal to any real category.
    Nil,
    Unknown,
    Delimiter,
    Separator,
    Known,
    OpeningBracket,
    ClosingBracket,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenKind {
    Unknown,
    Character,
    Word,
    Number,
    NumberLike,
    OrdinalNumber,
    Crc32,
    PossibleVideoRes,
    Year,
}

#[derive(Debug, Clone)]
pub(crate) struct Token {
    pub id: TokId,
    pub value: String,
    pub category: TokenCategory,
    pub kind: TokenKind,
    pub kw_category: KeywordCategory,
    pub kw_kind: KeywordKind,
    pub enclosed: bool,
    pub meta: MetadataCategory,
}

/// What a lookup of a missing token yields (Go's nil-safe token methods).
pub(crate) static NIL: Token = Token {
    id: TokId::MAX,
    value: String::new(),
    category: TokenCategory::Nil,
    kind: TokenKind::Unknown,
    kw_category: KeywordCategory::None,
    kw_kind: KeywordKind::Standalone,
    enclosed: false,
    meta: MetadataCategory::Unknown,
};

impl Token {
    pub fn new(id: TokId, value: impl Into<String>) -> Self {
        Token {
            id,
            value: value.into(),
            category: TokenCategory::Unknown,
            kind: TokenKind::Unknown,
            kw_category: KeywordCategory::None,
            kw_kind: KeywordKind::Standalone,
            enclosed: false,
            meta: MetadataCategory::Unknown,
        }
    }

    /// Updates the metadata category; the token becomes `Known` unless the category is unknown.
    pub fn set_meta(&mut self, mk: MetadataCategory) {
        self.meta = mk;
        self.category = if mk == MetadataCategory::Unknown {
            TokenCategory::Unknown
        } else {
            TokenCategory::Known
        };
    }

    pub fn set_keyword(&mut self, c: KeywordCategory, k: KeywordKind) {
        self.kw_category = c;
        self.kw_kind = k;
    }

    pub fn normalized_value(&self) -> String {
        normalize(&self.value)
    }

    pub fn is_metadata_category(&self, m: MetadataCategory) -> bool {
        self.meta == m
    }
    pub fn is_category(&self, c: TokenCategory) -> bool {
        self.category == c
    }
    pub fn is_keyword(&self) -> bool {
        self.kw_category != KeywordCategory::None
    }
    pub fn is_standalone_keyword(&self) -> bool {
        self.is_keyword() && self.kw_kind == KeywordKind::Standalone
    }
    #[allow(dead_code)]
    pub fn is_keyword_category(&self, c: KeywordCategory) -> bool {
        self.kw_category == c
    }
    pub fn is_opening_bracket(&self) -> bool {
        self.category == TokenCategory::OpeningBracket
    }
    pub fn is_closing_bracket(&self) -> bool {
        self.category == TokenCategory::ClosingBracket
    }
    pub fn is_unknown(&self) -> bool {
        self.category == TokenCategory::Unknown
    }
    pub fn is_delimiter(&self) -> bool {
        self.category == TokenCategory::Delimiter
    }
    pub fn is_separator(&self) -> bool {
        self.category == TokenCategory::Separator
    }
    pub fn is_word_kind(&self) -> bool {
        self.kind == TokenKind::Word
    }
    pub fn is_crc32(&self) -> bool {
        self.kind == TokenKind::Crc32
    }
    pub fn is_dot_delimiter(&self) -> bool {
        self.category == TokenCategory::Delimiter && self.value == "."
    }
    pub fn is_dash_separator(&self) -> bool {
        self.category == TokenCategory::Separator
            && matches!(
                self.value.as_str(),
                "-" | "\u{2013}" | "\u{2014}" | "\u{2015}"
            )
    }
    pub fn is_number_kind(&self) -> bool {
        self.kind == TokenKind::Number
    }
    pub fn is_number_like_kind(&self) -> bool {
        self.kind == TokenKind::NumberLike
    }
    pub fn is_number_or_like_kind(&self) -> bool {
        self.is_number_kind() || self.is_number_like_kind()
    }
    pub fn is_year(&self) -> bool {
        self.kind == TokenKind::Year
    }
    pub fn is_ordinal_number(&self) -> bool {
        self.kind == TokenKind::OrdinalNumber
    }
    pub fn is_file_ext(&self) -> bool {
        self.kw_category == KeywordCategory::FileExtension
    }

    /// True when the identified keyword is file/anime information rather than one of:
    /// none, year, release version, release group, season/part/volume/episode prefix.
    pub fn is_file_info_metadata(&self) -> bool {
        !matches!(
            self.kw_category,
            KeywordCategory::None
                | KeywordCategory::Year
                | KeywordCategory::ReleaseVersion
                | KeywordCategory::ReleaseGroup
                | KeywordCategory::SeasonPrefix
                | KeywordCategory::PartPrefix
                | KeywordCategory::VolumePrefix
                | KeywordCategory::EpisodePrefix
        )
    }
}
