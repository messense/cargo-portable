use super::{Archives, CHANNEL, Package, hash};
use anyhow::{Context, Result, ensure};
use std::{collections::VecDeque, fs, io::Read, path::PathBuf, thread};

// Count the current archive and the extra byte used to detect oversized bodies.
// Equal digests share a scratch file, including on case-insensitive hosts.
fn window(pins: &[Package]) -> &[Package] {
    let pins = &pins[..pins.len().min(4)];
    let mut bytes = 0;
    for (i, pin) in pins.iter().enumerate() {
        bytes += pin.size + 1;
        if bytes > 64 << 20
            || pins[..i]
                .iter()
                .any(|p| p.sha256.eq_ignore_ascii_case(&pin.sha256))
        {
            return &pins[..i];
        }
    }
    pins
}

impl Archives {
    fn scratch_path(&self, pin: &Package) -> Option<PathBuf> {
        self.scratch
            .as_ref()
            .map(|dir| dir.path().join(&pin.sha256))
    }

    pub(super) fn fetch(&self, pin: &Package) -> Result<Vec<u8>> {
        let read = |reader: &mut dyn Read| -> Result<Vec<u8>> {
            let mut blob = Vec::with_capacity(pin.size as usize + 1);
            reader.take(pin.size + 1).read_to_end(&mut blob)?;
            ensure!(
                blob.len() as u64 == pin.size && hash(&blob) == pin.sha256,
                "package hash: {}",
                pin.filename
            );
            Ok(blob)
        };
        let cached = self.scratch_path(pin);
        if let Some(path) = &cached
            && path.try_exists()?
        {
            return read(&mut fs::File::open(path)?);
        }
        let mut body = self
            .agent
            .get(format!("{CHANNEL}/{}/{}", pin.subdir, pin.filename))
            .call()
            .with_context(|| format!("fetch {}", pin.filename))?
            .into_body();
        let blob = read(&mut body.as_reader())?;
        if let Some(path) = cached {
            fs::write(path, &blob)?;
        }
        Ok(blob)
    }

    pub(super) fn prefetch<'a>(
        &self,
        pins: &'a [Package],
        mut consume: impl FnMut(&'a Package, Vec<u8>) -> Result<()>,
    ) -> Result<()> {
        self.platform.check_packages(pins)?;
        thread::scope(|scope| {
            let mut pending = VecDeque::new();
            for (i, pin) in pins.iter().enumerate() {
                for next in &window(&pins[i..])[pending.len()..] {
                    // Read scratch hits on demand. If threads are unavailable,
                    // the same synchronous path also handles cache misses.
                    let worker = if pending.is_empty()
                        || self.scratch_path(next).is_some_and(|p| p.exists())
                    {
                        None
                    } else {
                        thread::Builder::new()
                            .spawn_scoped(scope, move || self.fetch(next))
                            .ok()
                    };
                    pending.push_back(worker);
                }
                let blob = match pending.pop_front().unwrap() {
                    Some(worker) => worker.join().unwrap()?,
                    None => self.fetch(pin)?,
                };
                consume(pin, blob)?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_lookahead_by_count_bytes_and_scratch_identity() {
        let mut pins: Vec<_> = (0..5)
            .map(|i| Package {
                filename: format!("{i}.conda"),
                subdir: "noarch".into(),
                size: (16 << 20) - 1,
                sha256: format!("ab{i:062x}"),
            })
            .collect();
        assert_eq!(window(&pins).len(), 4);
        pins[0].size += 1;
        assert_eq!(window(&pins).len(), 3);
        assert_eq!(window(&pins[1..]).len(), 4);
        pins[2].sha256 = pins[0].sha256.to_uppercase();
        assert_eq!(window(&pins).len(), 2);
        assert_eq!(window(&pins[1..]).len(), 4);
    }
}
