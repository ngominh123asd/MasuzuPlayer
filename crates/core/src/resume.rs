use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Resume(Vec<(String, f64)>);

impl Resume {
    pub fn read(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default()
    }

    pub fn write(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let pending = path.with_extension("tmp");
        std::fs::write(&pending, serde_json::to_vec(&self.0)?)?;
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        std::fs::rename(pending, path)?;
        Ok(())
    }

    pub fn position(&mut self, key: &str) -> Option<f64> {
        let index = self.0.iter().position(|entry| entry.0 == key)?;
        let entry = self.0.remove(index);
        let position = entry.1;
        self.0.insert(0, entry);
        Some(position)
    }

    pub fn update(&mut self, key: String, position: f64, duration: Option<f64>) {
        self.0.retain(|entry| entry.0 != key);
        if position.is_finite()
            && position > 0.0
            && duration.is_none_or(|end| position < end * 0.95)
        {
            self.0.insert(0, (key, position));
            self.0.truncate(200);
        }
    }
}

pub fn fingerprint(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let count = size.min(65_536) as usize;
    let mut block = vec![0; count];
    let mut hash = blake3::Hasher::new();
    hash.update(&size.to_le_bytes());
    file.read_exact(&mut block)?;
    hash.update(&block);
    file.seek(SeekFrom::Start(size - count as u64))?;
    file.read_exact(&mut block)?;
    hash.update(&block);
    Ok(hash.finalize().to_hex().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_records_are_lru_capped_and_removed_near_the_end() {
        let mut resume = Resume::default();
        resume.update("first".into(), 12.0, Some(100.0));
        resume.update("second".into(), 24.0, Some(100.0));
        assert_eq!(resume.position("first"), Some(12.0));
        assert_eq!(resume.0[0].0, "first");

        for index in 0..205 {
            resume.update(format!("item-{index}"), 3.0, None);
        }
        assert_eq!(resume.0.len(), 200);
        assert!(resume.position("second").is_none());

        resume.update("first".into(), 95.0, Some(100.0));
        assert!(resume.position("first").is_none());
    }

    #[test]
    fn fingerprint_is_stable_for_the_same_file_contents() {
        let path = std::env::temp_dir().join(format!(
            "masuzu-resume-{}-{}.media",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, b"stable media bytes").unwrap();
        let first = fingerprint(&path).unwrap();
        let second = fingerprint(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn resume_records_round_trip_through_the_persistence_file() {
        let path = std::env::temp_dir().join(format!(
            "masuzu-resume-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut resume = Resume::default();
        resume.update("media-hash".into(), 42.5, Some(120.0));
        resume.write(&path).unwrap();
        let loaded = Resume::read(&path);
        std::fs::remove_file(path).unwrap();
        assert_eq!(loaded.0, vec![("media-hash".into(), 42.5)]);
    }
}
