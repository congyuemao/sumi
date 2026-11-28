use crate::layer::LayerId;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no layer with id {0}")]
    NoSuchLayer(LayerId),
    #[error("invalid parameter: {0}")]
    Invalid(String),
    #[error("nothing to {0}")]
    EmptyHistory(&'static str),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("png encoding error: {0}")]
    Png(#[from] png::EncodingError),
    /// A limit or problem worded for people (see [`crate::notice`]).
    #[error("{0}")]
    Notice(#[from] crate::notice::Notice),
}

pub type Result<T> = std::result::Result<T, Error>;
