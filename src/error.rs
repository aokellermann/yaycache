//! The reasons a run can stop early.

use std::io;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug)]
pub enum Error {
    /// The command line could not be parsed.
    Usage(String),
    /// Nothing more can be done.
    Fatal(String),
    /// Something failed and the user has already been told about it.
    Reported,
    /// Standard output could not be written.
    Output(io::Error),
}

impl Error {
    pub fn fatal(message: impl Into<String>) -> Self {
        Self::Fatal(message.into())
    }
}

/// `?` on an I/O error means that writing to standard output failed. Every
/// other I/O error is reported together with the path it concerns.
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Output(error)
    }
}
