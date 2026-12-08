use std::collections::BTreeSet;
use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

use bytes::Bytes;

use crate::module::{GENERATED_HEADER, Module};

pub(crate) enum Destination<'a> {
    Stdout,
    Directory(&'a Path),
    Check(&'a Path),
}

impl Destination<'_> {
    pub(crate) fn emit(self, root: &Module) -> Result<(), Box<dyn Error>> {
        match self {
            Self::Directory(path) => write_directory(root, path),
            Self::Check(path) if path.is_dir() => check_directory(root, path),
            Self::Check(path) => {
                let generated = render_inline(root)?;
                let existing = Bytes::from(fs::read(path).map_err(|err| {
                    format!("could not read generated file {}: {err}", path.display())
                })?);
                if generated != existing {
                    return Err(format!("generated bindings differ from {}", path.display()).into());
                }
                Ok(())
            }
            Self::Stdout => Ok(io::stdout().lock().write_all(&render_inline(root)?)?),
        }
    }
}

fn write_directory(root: &Module, destination: &Path) -> Result<(), Box<dyn Error>> {
    let name = destination
        .file_name()
        .ok_or("the output path must name a directory")?;
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let destination = parent.join(name);
    let staging = tempfile::tempdir_in(parent)?;
    let generated = staging.path().join("generated");
    render(root, &generated)?;

    let metadata = match fs::symlink_metadata(&destination) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(fs::rename(generated, destination)?);
        }
        Err(error) => return Err(error.into()),
        Ok(metadata) => metadata,
    };
    if !metadata.is_dir() {
        return Err(format!("{} is not a directory", destination.display()).into());
    }
    verify_managed_files(&destination)?;

    let previous = staging.path().join("previous");
    fs::rename(&destination, &previous)?;
    if let Err(error) = fs::rename(generated, &destination) {
        if let Err(restore) = fs::rename(&previous, &destination) {
            let saved = staging.keep().join("previous");
            return Err(format!(
                "could not install generated bindings: {error}; could not restore previous bindings: {restore}; backup at {}",
                saved.display()
            ).into());
        }
        return Err(error.into());
    }
    Ok(())
}

fn verify_managed_files(directory: &Path) -> Result<(), Box<dyn Error>> {
    for path in files(directory)? {
        let file = directory.join(path);
        let mut header = [0; GENERATED_HEADER.len()];
        File::open(&file)?
            .read_exact(&mut header)
            .map_err(|error| format!("cannot replace {}: {error}", file.display()))?;
        if header != GENERATED_HEADER.as_bytes() {
            return Err(format!("cannot replace unmanaged file {}", file.display()).into());
        }
    }
    Ok(())
}

fn check_directory(root: &Module, destination: &Path) -> Result<(), Box<dyn Error>> {
    let staging = tempfile::tempdir()?;
    render(root, staging.path())?;
    let expected = files(staging.path())?;
    let existing = files(destination)?;
    if let Some(path) = expected.difference(&existing).next() {
        return Err(format!(
            "missing generated file {}",
            destination.join(path).display()
        )
        .into());
    }
    if let Some(path) = existing.difference(&expected).next() {
        return Err(format!("unexpected file {}", destination.join(path).display()).into());
    }
    for path in expected {
        let existing_path = destination.join(&path);
        if fs::read(staging.path().join(path))? != fs::read(&existing_path)? {
            return Err(
                format!("generated bindings differ from {}", existing_path.display()).into(),
            );
        }
    }
    Ok(())
}

fn render(root: &Module, directory: &Path) -> Result<(), Box<dyn Error>> {
    root.write_to(directory)?;
    let status = Command::new("rustfmt")
        .args(["--edition", "2024"])
        .arg(directory.join("mod.rs"))
        .status()
        .map_err(|error| format!("could not start rustfmt: {error}"))?;
    if !status.success() {
        return Err(format!("rustfmt exited with {status}").into());
    }
    Ok(())
}

fn files(directory: &Path) -> io::Result<BTreeSet<PathBuf>> {
    let mut directories = vec![PathBuf::new()];
    let mut paths = BTreeSet::new();
    while let Some(relative) = directories.pop() {
        for entry in fs::read_dir(directory.join(&relative))? {
            let entry = entry?;
            let path = relative.join(entry.file_name());
            let file_type = entry.file_type()?;
            if file_type.is_dir() {
                directories.push(path);
            } else if file_type.is_file() {
                paths.insert(path);
            } else {
                return Err(io::Error::other(format!(
                    "unsupported entry in generated directory: {}",
                    entry.path().display()
                )));
            }
        }
    }
    Ok(paths)
}

fn render_inline(root: &Module) -> Result<Bytes, Box<dyn Error>> {
    let tokens = root.inline();
    let source = tokens.to_string();
    syn::parse2::<syn::File>(tokens)?;
    let mut formatter = Command::new("rustfmt")
        .args(["--edition", "2024"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|err| format!("could not start rustfmt: {err}"))?;
    let mut input = formatter
        .stdin
        .take()
        .ok_or("could not open rustfmt stdin")?;

    // Drain formatter stdout while writing stdin so neither pipe can block the other.
    let (output, written) = thread::scope(|scope| {
        let writer = scope.spawn(move || input.write_all(source.as_bytes()));
        (formatter.wait_with_output(), writer.join())
    });
    let output = output?;
    if !output.status.success() {
        return Err(format!("rustfmt exited with {}", output.status).into());
    }
    written.map_err(|_panic| "rustfmt input worker panicked")??;
    Ok(Bytes::from(output.stdout))
}
