use app_core::{CoreError, CoreHandle};
use std::io::{Seek, SeekFrom, Write};

#[tokio::test]
async fn reads_bounded_regular_files_as_raw_bytes() {
    let dir = std::env::temp_dir().join(format!("mqtt-publish-file-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let text = dir.join("text.txt");
    let binary = dir.join("binary.bin");
    let empty = dir.join("empty.bin");
    let oversized = dir.join("oversized.bin");
    std::fs::write(&text, "hello \u{1f600}\n").unwrap();
    std::fs::write(&binary, [0, 255, 10, 128]).unwrap();
    std::fs::write(&empty, []).unwrap();
    let mut file = std::fs::File::create(&oversized).unwrap();
    file.seek(SeekFrom::Start(16 * 1024 * 1024)).unwrap();
    file.write_all(&[0]).unwrap();
    drop(file);

    let core = CoreHandle::open(dir.join("data")).unwrap();
    assert_eq!(
        core.read_publish_file(text).await.unwrap().as_ref(),
        "hello \u{1f600}\n".as_bytes()
    );
    assert_eq!(
        core.read_publish_file(binary).await.unwrap().as_ref(),
        &[0, 255, 10, 128]
    );
    assert!(core.read_publish_file(empty).await.unwrap().is_empty());
    assert!(matches!(
        core.read_publish_file(oversized).await,
        Err(CoreError::Import)
    ));
    assert!(matches!(
        core.read_publish_file(dir.clone()).await,
        Err(CoreError::Import)
    ));
    assert!(matches!(
        core.read_publish_file(dir.join("missing")).await,
        Err(CoreError::Import)
    ));
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(dir);
}
