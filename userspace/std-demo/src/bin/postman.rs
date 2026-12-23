#![feature(potompridumau_process)]

use std::io::Read;
use std::{
    env, fs, io,
    os::potompridumau,
    path::{Path, PathBuf},
    process::ExitCode,
};

const REPO: &str = "/packages";
const DB: &str = "/data/postman";
const BIN: &str = "/data/bin";
const SHARE: &str = "/data/share";
const USAGE: &str = "postman list | installed | info NAME | -i [-c] NAME | -r NAME";

fn valid(name: &str) -> bool {
    name.len() <= 31
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

// Extra executable names are single FAT path components, never paths from
// the package or receipt. Package names keep their stricter grammar.
fn valid_command(name: &str) -> bool {
    name.len() <= 31
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && !name.ends_with('.')
        && name.bytes().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'_')
        })
}

fn commands(src: &Path, package: &str) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    let dir = src.join("bin");
    if dir.try_exists()? {
        for item in fs::read_dir(dir)? {
            let item = item?;
            let name = item.file_name().to_string_lossy().to_ascii_lowercase();
            if !valid_command(&name)
                || !item.file_type()?.is_file()
                || name == package
                || names.contains(&name)
            {
                return Err(io::Error::other("invalid extra command"));
            }
            names.push(name);
        }
        names.sort();
    }
    Ok(names)
}

fn list(installed: bool) -> io::Result<()> {
    let root = if installed { DB } else { REPO };
    if installed && !Path::new(DB).try_exists()? {
        return Ok(());
    }
    for item in fs::read_dir(root)? {
        let item = item?;
        let name = item.file_name().to_string_lossy().to_ascii_lowercase();
        if valid(&name) && item.file_type()?.is_dir() != installed {
            println!("{name}");
        }
    }
    Ok(())
}

fn info(name: &str) -> io::Result<()> {
    let dir = Path::new(REPO).join(name);
    print!("{}", fs::read_to_string(dir.join("info"))?);
    let extra = commands(&dir, name)?;
    if !extra.is_empty() {
        println!("Commands: {name}, {}", extra.join(", "));
    }
    println!(
        "Source: {}",
        if dir.join("main.c").try_exists()? {
            "yes"
        } else {
            "no"
        }
    );
    println!(
        "Installed: {}",
        if Path::new(DB).join(name).try_exists()? {
            "yes"
        } else {
            "no"
        }
    );
    Ok(())
}

fn check_program(path: &Path) -> io::Result<()> {
    let mut header = [0; 20];
    fs::File::open(path)?.read_exact(&mut header)?;
    if &header[..7] != b"\x7fELF\x02\x01\x01" || header[16..20] != [2, 0, 62, 0] {
        return Err(io::Error::other("expected x86-64 ELF executable"));
    }
    Ok(())
}

fn copy(src: &Path, dst: &Path) -> io::Result<()> {
    let size = fs::metadata(src)?.len();
    if fs::copy(src, dst)? != size {
        return Err(io::Error::other("incomplete package file"));
    }
    Ok(())
}

fn c_compiler() -> io::Result<&'static Path> {
    // Keep the existing compiler on devtools images. On a base ISO use
    // Clang only when Postman has actually installed the package.
    let slimcc = Path::new("/bin/slimcc");
    if slimcc.is_file() {
        return Ok(slimcc);
    }
    let clang = Path::new("/data/bin/clang");
    if Path::new(DB).join("clang").is_file() && clang.is_file() {
        return Ok(clang);
    }
    Err(io::Error::other(
        "C compiler missing, install clang or build the ISO with make devtools",
    ))
}

fn install(name: &str, compile: bool) -> io::Result<()> {
    let src = Path::new(REPO).join(name);
    if !src.join("info").try_exists()? {
        return Err(io::Error::other("package not found on /packages"));
    }
    if compile && !src.join("main.c").try_exists()? {
        return Err(io::Error::other("binary-only package, omit -c"));
    }
    let compiler = compile.then(c_compiler).transpose()?;
    for dir in [DB, BIN, SHARE] {
        fs::create_dir_all(dir)?;
    }
    let record = Path::new(DB).join(name);
    let binary = Path::new(BIN).join(name);
    let assets = Path::new(SHARE).join(name);
    let stage = Path::new(DB).join(format!("{name}.tmp"));
    let extra = commands(&src, name)?;
    let destinations: Vec<_> = extra.iter().map(|cmd| Path::new(BIN).join(cmd)).collect();
    for path in [&record, &binary, &assets].into_iter().chain(&destinations) {
        if path.try_exists()? {
            return Err(io::Error::other(format!(
                "{} already exists",
                path.display()
            )));
        }
    }
    fs::create_dir(&stage)?;
    let program = stage.join("program");
    let receipt = stage.join("receipt");
    let mut created_share = false;
    let mut published = Vec::new();
    let result = (|| {
        let mut files = String::new();
        let mut pending = Vec::new();
        for (index, cmd) in extra.iter().enumerate() {
            let file = stage.join(format!("extra-{index}"));
            copy(&src.join("bin").join(cmd), &file)?;
            check_program(&file)?;
            pending.push(file);
            files.push_str(&format!("bin/{cmd}\n"));
        }
        if let Some(compiler) = compiler {
            let source = src.join("main.c");
            let args = [source.as_os_str(), "-o".as_ref(), program.as_os_str()];
            println!("Compiling {name} with {}", compiler.display());
            if potompridumau::run(compiler, &args)? != Some(0) {
                return Err(io::Error::other("compilation failed"));
            }
        } else {
            copy(&src.join("program"), &program)?;
        }
        check_program(&program)?;
        if src.join("share").try_exists()? {
            fs::create_dir(&assets)?;
            created_share = true;
            for entry in fs::read_dir(src.join("share"))? {
                let entry = entry?;
                let filename = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| io::Error::other("invalid asset name"))?;
                if !safe_file(&filename) {
                    return Err(io::Error::other("invalid asset name"));
                }
                copy(&entry.path(), &assets.join(&filename))?;
                files.push_str(&filename);
                files.push('\n');
            }
        }
        fs::write(&receipt, files)?;
        for (from, to) in pending
            .iter()
            .zip(&destinations)
            .chain([(&program, &binary)])
        {
            fs::rename(from, to)?;
            published.push(to);
        }
        fs::rename(&receipt, &record)
    })();
    if result.is_err() {
        for path in published.into_iter().rev() {
            let _ = fs::remove_file(path);
        }
        if created_share {
            let _ = fs::remove_dir_all(&assets);
        }
    }
    let _ = fs::remove_dir_all(&stage);
    result?;
    println!("Installed {name}");
    Ok(())
}

fn safe_file(file: &str) -> bool {
    !matches!(file, "" | "." | "..") && !file.contains(['/', '\\', '\r', '\n'])
}

fn remove(name: &str) -> io::Result<()> {
    let record = Path::new(DB).join(name);
    if !record.try_exists()? {
        return Err(io::Error::other("package is not installed"));
    }
    let files = fs::read_to_string(&record)?;
    let assets = Path::new(SHARE).join(name);
    // Validate the entire receipt before removing anything. Older receipts
    // contain only bare filenames relative to share/<package>.
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut has_assets = false;
    for entry in files.lines() {
        if let Some(cmd) = entry.strip_prefix("bin/").filter(|s| valid_command(s)) {
            paths.push(Path::new(BIN).join(cmd));
        } else if safe_file(entry) {
            paths.push(assets.join(entry));
            has_assets = true;
        } else {
            return Err(io::Error::other("invalid receipt"));
        }
    }
    for path in paths.into_iter().chain([Path::new(BIN).join(name)]) {
        if path.try_exists()? {
            fs::remove_file(path)?;
        }
    }
    if has_assets && assets.try_exists()? && fs::read_dir(&assets)?.next().is_none() {
        fs::remove_dir(assets)?;
    }
    fs::remove_file(record)?;
    println!("Removed {name}");
    Ok(())
}

fn run() -> io::Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["list"] => list(false),
        ["installed"] => list(true),
        ["info", name] if valid(name) => info(name),
        ["-i", name] if valid(name) => install(name, false),
        ["-i", "-c", name] | ["-c", "-i", name] | ["-i", name, "-c"] if valid(name) => {
            install(name, true)
        }
        ["-r", name] if valid(name) => remove(name),
        [] | ["--help"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(io::Error::other(USAGE)),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("postman: {e}");
            ExitCode::FAILURE
        }
    }
}
