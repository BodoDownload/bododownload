// A single atomic rename publishes both the signed metadata and the bytes.
// JSON escaping guarantees a one-line header, even for formatted manifests.
fn persist(directory: &Path, feed: &Feed, package: &[u8]) -> Result<()> {
    fs::create_dir_all(directory)?;
    let mut file = NamedTempFile::new_in(directory)?;
    serde_json::to_writer(&mut file, feed)?;
    file.write_all(b"\n")?;
    file.write_all(package)?;
    file.as_file().sync_all()?;
    file.persist(directory.join("pending"))?;
    Ok(())
}
