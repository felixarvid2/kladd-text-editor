//! En ordnad kö för historiken. Filhandtaget följer den sparade versionen
//! även när nästa sparning atomärt byter ut sökvägen.
use super::*;
use std::fs::File;
use std::sync::mpsc::{self, SyncSender};

enum Content {
    Bytes(Vec<u8>),
    File(File, u64, Option<std::time::SystemTime>),
}
enum Task {
    Save { root: PathBuf, path: PathBuf, stamp: u64, content: Content },
    Flush(mpsc::Sender<()>),
}

#[derive(Default)]
pub struct Writer(Option<SyncSender<Task>>);

impl Writer {
    pub fn enqueue(&mut self, root: PathBuf, path: &Path, bytes: Option<Vec<u8>>) {
        let content = match bytes {
            Some(data) => Content::Bytes(data),
            None => {
                let Ok(file) = File::open(path) else { return };
                let Ok(meta) = file.metadata() else { return };
                Content::File(file, meta.len(), meta.modified().ok())
            }
        };
        let tx = self.0.get_or_insert_with(|| {
            let (tx, rx) = mpsc::sync_channel(2);
            std::thread::spawn(move || {
                while let Ok(task) = rx.recv() {
                    match task {
                        Task::Save { root, path, stamp, content } => match content {
                            Content::Bytes(bytes) => {
                                let _ = record(&root, &path, &bytes, stamp, &Limits::default());
                            }
                            Content::File(file, size, modified) => {
                                if file
                                    .metadata()
                                    .is_ok_and(|m| m.len() == size && m.modified().ok() == modified)
                                {
                                    let _ = record_reader(&root, &path, file, size, stamp, &Limits::default());
                                }
                            }
                        },
                        Task::Flush(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            });
            tx
        });
        let _ = tx.send(Task::Save { root, path: path.to_owned(), stamp: now_ms(), content });
    }

    pub fn flush(&self) {
        if let Some(tx) = &self.0 {
            let (done, wait) = mpsc::channel();
            if tx.send(Task::Flush(done)).is_ok() {
                let _ = wait.recv();
            }
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_writer_keeps_snapshot_and_order() {
        let temp = crate::app::ui_tests::TempDir::new();
        let root = temp.join("history");
        let path = temp.write("a.txt", "ett");
        let mut writer = Writer::default();
        writer.enqueue(root.clone(), &path, None);
        crate::doc::write_atomic(&path, b"tvv").unwrap();
        writer.enqueue(root.clone(), &path, Some(b"tvv".to_vec()));
        writer.enqueue(root.clone(), &path, None);
        writer.flush();
        let versions = list(&root, &path);
        assert_eq!(versions.len(), 2);
        assert_eq!(read(&root, &path, versions[1].ts_ms).unwrap(), b"ett");
        assert_eq!(read(&root, &path, versions[0].ts_ms).unwrap(), b"tvv");
    }
}
