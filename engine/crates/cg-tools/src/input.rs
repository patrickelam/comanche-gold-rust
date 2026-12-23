use crate::pff::open_pff;
use crate::CliError;
use std::fs;

pub enum BytesSource<'a> {
    File(&'a str),
    PffEntry { archive: &'a str, entry: &'a str },
}

pub fn read_source(source: BytesSource<'_>) -> Result<Vec<u8>, CliError> {
    match source {
        BytesSource::File(path) => {
            fs::read(path).map_err(|e| CliError::runtime(format!("{path}: {e}")))
        }
        BytesSource::PffEntry { archive, entry } => {
            let mut pff = open_pff(archive).map_err(CliError::runtime)?;
            pff.extract(entry)
                .map_err(|e| CliError::runtime(format!("{archive}: {e}")))?
                .ok_or_else(|| CliError::runtime(format!("{archive}: entry not found: {entry}")))
        }
    }
}
