use crate::args::Download;
use anyhow::{ensure, Context, Result};
use bododownload_engine::{valid_file_name, AddRequest, Engine};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub struct Destination {
    pub directory: PathBuf,
    name: Option<String>,
}

impl Destination {
    pub fn new(input: &Download, state: &Path) -> Result<Self> {
        let (parent, name) = if let Some(path) = &input.output {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .context("Expected a file name after --output.")?;
            ensure!(
                name.trim() == name
                    && valid_file_name(name)
                    && path.as_os_str().to_string_lossy().ends_with(name)
                    && !path.is_dir(),
                "Invalid output file name."
            );
            (path.parent(), Some(name.to_owned()))
        } else {
            (input.directory.as_deref(), None)
        };
        let parent = parent
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent).context("Cannot create the destination directory.")?;
        let directory = parent.canonicalize()?;
        ensure!(
            !directory.starts_with(state.join("queue"))
                && !directory.starts_with(state.join("control")),
            "Choose a destination outside the queue and control folders."
        );
        Ok(Self { directory, name })
    }

    pub async fn enqueue(self, engine: &Engine, input: &Download) -> Result<Vec<String>> {
        let directory = self
            .directory
            .to_str()
            .context("The destination must be a Unicode path.")?;
        let mut ids = Vec::with_capacity(input.urls.len());
        for url in &input.urls {
            let request = AddRequest {
                url: url.clone(),
                directory: directory.to_owned(),
                file_name: self.name.clone(),
                connections: input.connections,
            };
            match engine.add_file(request, input.sha256).await {
                Ok(item) => ids.push(item.id),
                Err(error) => {
                    // No dispatch until the whole invocation has been admitted.
                    for id in &ids {
                        engine.remove(id)?;
                    }
                    return Err(error.into());
                }
            }
        }
        Ok(ids)
    }
}
