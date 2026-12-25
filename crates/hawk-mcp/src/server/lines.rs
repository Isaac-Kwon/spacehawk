//! Splitting the input into lines of limited length.

use std::io::{self, BufRead, ErrorKind};

/// The longest message that is accepted, in bytes without the end of the line.
pub const MAX_LINE: usize = 4 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    /// A line without its `\n`.
    Text(Vec<u8>),
    /// A line over the limit. Its rest is skipped with the next call, so that the client gets
    /// an answer even if the line never ends.
    TooLong,
    End,
}

pub struct Lines<R> {
    input: R,
    limit: usize,
    skipping: bool,
    first: bool,
}

impl<R: BufRead> Lines<R> {
    pub fn new(input: R, limit: usize) -> Self {
        Self {
            input,
            limit,
            skipping: false,
            first: true,
        }
    }

    pub fn next(&mut self) -> io::Result<Line> {
        let mut line = Vec::new();
        loop {
            let ready = match self.input.fill_buf() {
                Ok(ready) => ready,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            if ready.is_empty() {
                // The last line may lack its `\n`.
                return Ok(if line.is_empty() {
                    Line::End
                } else {
                    self.text(line)
                });
            }
            let part = ready.split(|&byte| byte == b'\n').next().unwrap_or(ready);
            let ended = part.len() < ready.len();
            let used = part.len() + usize::from(ended);
            let too_long = !self.skipping && part.len() > self.limit.saturating_sub(line.len());
            if !self.skipping && !too_long {
                line.extend_from_slice(part);
            }
            self.input.consume(used);
            if too_long {
                self.skipping = !ended;
                self.first = false;
                return Ok(Line::TooLong);
            }
            if ended && !std::mem::take(&mut self.skipping) {
                return Ok(self.text(line));
            }
        }
    }

    /// Some programs put a byte order mark in front of the first line.
    fn text(&mut self, mut line: Vec<u8>) -> Line {
        if std::mem::take(&mut self.first) && line.starts_with(b"\xef\xbb\xbf") {
            line.drain(..3);
        }
        Line::Text(line)
    }
}

#[cfg(test)]
mod tests {
    use std::io::BufReader;

    use super::{Line, Lines};

    fn read(input: &[u8], limit: usize, buffer: usize) -> Vec<Line> {
        let mut lines = Lines::new(BufReader::with_capacity(buffer, input), limit);
        let mut all = Vec::new();
        loop {
            match lines.next().expect("reading memory") {
                Line::End => return all,
                line => all.push(line),
            }
        }
    }

    #[test]
    fn lines_of_every_kind() {
        let text = |text: &str| Line::Text(text.into());
        for buffer in [1, 2, 3, 7, 100] {
            assert_eq!(
                read(
                    b"\xef\xbb\xbfab\n\nabcdef\nabcd\n12345\nx\r\nend",
                    4,
                    buffer
                ),
                [
                    // The mark counts too, so the first line is over the limit of 4.
                    Line::TooLong,
                    text(""),
                    Line::TooLong,
                    text("abcd"),
                    Line::TooLong,
                    text("x\r"),
                    text("end"),
                ],
                "buffer {buffer}"
            );
            assert_eq!(
                read(b"\xef\xbb\xbfab\n\xef\xbb\xbf\n", 9, buffer),
                [text("ab"), Line::Text(b"\xef\xbb\xbf".into())]
            );
            assert_eq!(read(b"12345", 4, buffer), [Line::TooLong]);
            assert_eq!(read(b"", 4, buffer), []);
        }
    }
}
