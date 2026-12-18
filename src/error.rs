use std::ops::Range;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("reading config '{path}'")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("parsing config '{path}'")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },

    #[error("unknown citation preset: '{0}'")]
    UnknownPreset(String),

    #[error("invalid pattern in rule '{name}'")]
    InvalidPattern {
        name: String,
        #[source]
        source: regex_lite::Error,
    },

    #[error("pattern of rule '{name}' matches empty text")]
    EmptyMatchingPattern { name: String },

    #[error("rule '{name}': 'in' must name at least one region")]
    NoRegions { name: String },

    #[error("invalid ignore pattern '{pattern}'")]
    InvalidIgnorePattern {
        pattern: String,
        #[source]
        source: ignore::Error,
    },

    #[error("compiling ignore patterns")]
    CompileIgnorePatterns {
        #[source]
        source: ignore::Error,
    },

    #[error("config validation: {0}")]
    Validation(String),
}

#[derive(Debug, thiserror::Error)]
pub enum WikiError {
    #[error("wiki root not found (searched ancestors of {start})")]
    RootNotFound { start: PathBuf },

    #[error("reading '{path}'")]
    ReadFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("writing '{path}'")]
    WriteFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("walking '{path}'")]
    Walk {
        path: PathBuf,
        #[source]
        source: ignore::Error,
    },

    #[error("invalid ignore pattern '{pattern}'")]
    InvalidIgnorePattern {
        pattern: String,
        #[source]
        source: ignore::Error,
    },

    #[error("compiling ignore patterns")]
    CompileIgnorePatterns {
        #[source]
        source: ignore::Error,
    },

    #[error("frontmatter in '{path}'")]
    Frontmatter {
        path: PathBuf,
        #[source]
        source: FrontmatterError,
    },

    #[error(transparent)]
    PageArg(#[from] PageArgError),

    #[error("target path already exists: '{path}'")]
    TargetPathExists { path: PathBuf },

    #[error("path is outside wiki root: '{path}'")]
    PathOutsideRoot { path: PathBuf },

    #[error("invalid edit range {range:?} for '{path}' with {source_len} bytes")]
    InvalidEditRange {
        path: PathBuf,
        range: Range<usize>,
        source_len: usize,
    },

    #[error("overlapping edits for '{path}' at byte ranges {first:?} and {second:?}")]
    OverlappingEdits {
        path: PathBuf,
        first: Range<usize>,
        second: Range<usize>,
    },

    #[error("duplicate page ID '{id}' in '{path1}' and '{path2}'")]
    DuplicatePageId {
        id: String,
        path1: PathBuf,
        path2: PathBuf,
    },

    #[error("duplicate page name or alias '{name}' in '{path1}' and '{path2}'")]
    DuplicatePageName {
        name: String,
        path1: PathBuf,
        path2: PathBuf,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum FrontmatterError {
    #[error("no frontmatter")]
    NoFrontmatter,

    #[error("field '{field}' not found")]
    MissingField { field: String },

    #[error("frontmatter is not a YAML mapping")]
    NotMapping,

    #[error("YAML error near '{context}'")]
    Yaml {
        #[source]
        source: Box<serde_yml::Error>,
        context: String,
    },
}

/// A command-line argument that should name a page but does not.
#[derive(Debug, thiserror::Error)]
pub enum PageArgError {
    #[error("no page named '{0}': expected a page name or alias, or a path to a page")]
    UnknownName(String),

    #[error("'{path}' is not a page: {reason}")]
    NotAPage {
        path: String,
        reason: NotAPageReason,
    },
}

/// Why a path argument names no page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NotAPageReason {
    #[error("it is outside the wiki root")]
    OutsideRoot,
    #[error("no such file")]
    Missing,
    #[error("it is verbatim or ignored")]
    Excluded,
    #[error("it is outside the configured wiki directories")]
    Unmanaged,
}

#[derive(Debug, thiserror::Error)]
pub enum RenameError {
    #[error(transparent)]
    Wiki(#[from] WikiError),

    #[error("target page already exists: '{path}'")]
    TargetExists { path: PathBuf },
}

impl WikiError {
    /// Attribute an edit range error to the file being edited.
    pub fn from_edit_range(path: &std::path::Path, error: crate::splice::EditRangeError) -> Self {
        use crate::splice::EditRangeError;
        let path = path.to_path_buf();
        match error {
            EditRangeError::Invalid { range, text_len } => Self::InvalidEditRange {
                path,
                range,
                source_len: text_len,
            },
            EditRangeError::Overlapping { first, second } => Self::OverlappingEdits {
                path,
                first,
                second,
            },
        }
    }
}
