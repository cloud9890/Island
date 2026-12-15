//! Buffer complete UTF-8 SSE lines before decoding network chunks.
#[derive(Default)]
pub struct Lines {
    pending: Vec<u8>,
}
impl Lines {
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<String>, String> {
        let previous_len = self.pending.len();
        self.pending.extend_from_slice(bytes);
        let mut lines = Vec::new();
        let mut consumed = 0;
        for (i, byte) in self.pending.iter().enumerate().skip(previous_len) {
            if *byte == b'\n' {
                if i - consumed > 1024 * 1024 {
                    return Err("AI stream line exceeds 1 MiB".into());
                }
                let line = std::str::from_utf8(&self.pending[consumed..i])
                    .map_err(|_| "Invalid UTF-8 in AI stream")?;
                lines.push(line.trim_end_matches('\r').to_owned());
                consumed = i + 1;
            }
        }
        self.pending.drain(..consumed);
        if self.pending.len() > 1024 * 1024 {
            return Err("AI stream line exceeds 1 MiB".into());
        }
        Ok(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_unicode_at_every_chunk_boundary() {
        let input = "data: {\"text\":\"नमस्ते 你好 🌍\"}\r\n\ndata: [DONE]\n";
        for split in 0..=input.len() {
            let mut reader = Lines::default();
            let mut lines = reader.push(&input.as_bytes()[..split]).unwrap();
            lines.extend(reader.push(&input.as_bytes()[split..]).unwrap());
            assert_eq!(
                lines,
                vec!["data: {\"text\":\"नमस्ते 你好 🌍\"}", "", "data: [DONE]"]
            );
        }
        assert!(Lines::default().push(&[255, b'\n']).is_err());
        assert!(Lines::default().push(&vec![b'x'; 1024 * 1024 + 1]).is_err());
    }
}
