//! One markdown file per listening session, flushed as lines arrive.

use anyhow::Result;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use time::OffsetDateTime;

#[derive(Clone)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
}

pub fn list() -> Vec<Entry> {
    let dir = directory();
    let mut entries = Vec::new();
    if let Ok(read) = std::fs::read_dir(&dir) {
        for item in read.flatten() {
            let path = item.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
                continue;
            }
            let name = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
                .unwrap_or_default();
            entries.push(Entry { name, path });
        }
    }
    entries.sort_by(|a, b| b.name.cmp(&a.name));
    entries
}

pub fn read_lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .map(|text| text.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

pub struct Session {
    path: PathBuf,
    file: File,
    started: OffsetDateTime,
}

fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

pub fn directory() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join("Documents/Meetlog")
}

impl Session {
    pub fn create() -> Result<Self> {
        Self::create_in(directory())
    }

    pub fn create_in(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let started = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
        let name = format!(
            "{:04}-{:02}-{:02}-{:02}{:02}.md",
            started.year(),
            u8::from(started.month()),
            started.day(),
            started.hour(),
            started.minute()
        );
        let path = dir.join(name);
        let mut file = File::create(&path)?;
        writeln!(
            file,
            "# Meetlog\n\nStarted {:04}-{:02}-{:02} at {:02}:{:02}\n",
            started.year(),
            u8::from(started.month()),
            started.day(),
            started.hour(),
            started.minute()
        )?;
        Ok(Self {
            path,
            file,
            started,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default()
    }

    pub fn append(&mut self, channel: usize, at: f64, text: &str) -> Result<()> {
        let who = if channel == 0 { "You" } else { "Them" };
        let wall = self.started + time::Duration::milliseconds((at * 1000.0) as i64);
        writeln!(
            self.file,
            "**{who}** `{}` · {:02}:{:02} · {text}",
            clock(at),
            wall.hour(),
            wall.minute()
        )?;
        self.file.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_header_and_lines() {
        let dir = std::env::temp_dir().join("meetlog-session-test");
        let _ = std::fs::remove_dir_all(&dir);
        let mut session = Session::create_in(dir.clone()).unwrap();
        session.append(0, 1.5, "Hola").unwrap();
        session.append(1, 62.0, "Hello").unwrap();
        let text = std::fs::read_to_string(session.path()).unwrap();
        assert!(text.starts_with("# Meetlog"));
        assert!(text.contains("**You** `00:01`"));
        assert!(text.contains("**Them** `01:02`"));
        assert!(text.contains("Hola"));
        assert!(text.contains("Hello"));
    }
}
