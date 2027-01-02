use super::BuildPaths;
use super::util::{
    checked_extract_tar, command_output, copy_file, ensure_little_endian, insert_once, run_checked,
};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const UPSTREAM: &str = "https://github.com/tonioni/WinUAE.git";
const COMMON_NAME: &str = "rumiga-common.inc";
const PROBE_NAME: &str = "rumiga.inc";
const AUDIO_NAME: &str = "rumiga-audio.inc";

fn binary(paths: &BuildPaths) -> PathBuf {
    paths.winuae_out.join("build/winuae")
}

fn stamp(paths: &BuildPaths) -> PathBuf {
    paths.winuae_out.join("build/reference.sha256")
}

fn fingerprint(paths: &BuildPaths) -> Result<String, String> {
    let inputs = [
        paths.common_probe.clone(),
        paths.winuae_probe.clone(),
        paths.winuae_audio_probe.clone(),
        paths
            .root
            .join("tools/conformance/examples/uae/native/winuae_build.rs"),
        paths
            .root
            .join("tools/conformance/examples/uae/native/audio.rs"),
        paths
            .root
            .join("tools/conformance/examples/uae/native/util.rs"),
        binary(paths),
    ];
    let mut digest = Sha256::new();
    digest.update(super::REVISION.as_bytes());
    for path in inputs {
        let contents = fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        digest.update(Sha256::digest(contents));
    }
    Ok(super::util::hex_digest(&digest.finalize()))
}

pub fn verify_build(paths: &BuildPaths) -> Result<PathBuf, String> {
    let executable = binary(paths);
    let fingerprint_path = stamp(paths);
    if !executable.is_file() || !fingerprint_path.is_file() {
        return Err("Missing or stale WinUAE build. Run the native WinUAE builder".into());
    }
    let stamped = fs::read_to_string(&fingerprint_path)
        .map_err(|error| format!("{}: {error}", fingerprint_path.display()))?;
    if stamped.trim() != fingerprint(paths)? {
        return Err("Missing or stale WinUAE build. Run the native WinUAE builder".into());
    }
    Ok(executable)
}

pub fn build(paths: &BuildPaths, repo: Option<&Path>) -> Result<PathBuf, String> {
    ensure_little_endian("The reference writer")?;
    fs::create_dir_all(&paths.winuae_out)
        .map_err(|error| format!("{}: {error}", paths.winuae_out.display()))?;
    let source = paths.winuae_out.join("src");
    let build_dir = paths.winuae_out.join("build");
    if source.exists() || build_dir.exists() {
        return Err(format!(
            "Move the previous src and build directories aside first in {}",
            paths.winuae_out.display()
        ));
    }
    let repo_path = if let Some(path) = repo {
        path.to_path_buf()
    } else {
        let upstream = paths.winuae_out.join("upstream");
        run_checked(
            Command::new("git").args(["init", "-q"]).arg(&upstream),
            "WinUAE repository initialization",
        )?;
        run_checked(
            Command::new("git").arg("-C").arg(&upstream).args([
                "fetch",
                "--no-tags",
                "--depth=1",
                UPSTREAM,
                super::REVISION,
            ]),
            "WinUAE pinned fetch",
        )?;
        upstream
    };
    export_snapshot(&repo_path, &source, paths)?;
    instrument(&source, paths)?;
    configure(&source, &build_dir)?;
    let executable = binary(paths);
    let stamp_contents = format!("{}\n", fingerprint(paths)?);
    fs::write(stamp(paths), stamp_contents)
        .map_err(|error| format!("{}: {error}", stamp(paths).display()))?;
    Ok(executable)
}

fn export_snapshot(repo: &Path, source: &Path, paths: &BuildPaths) -> Result<(), String> {
    let revision = format!("{}^{{commit}}", super::REVISION);
    run_checked(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["cat-file", "-e", &revision]),
        "WinUAE pin validation",
    )?;
    fs::create_dir(source).map_err(|error| format!("{}: {error}", source.display()))?;
    let archive_file = tempfile::NamedTempFile::new_in(&paths.winuae_out)
        .map_err(|error| format!("{}: {error}", paths.winuae_out.display()))?;
    let output = File::create(archive_file.path())
        .map_err(|error| format!("{}: {error}", archive_file.path().display()))?;
    run_checked(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["archive", super::REVISION])
            .stdout(Stdio::from(output)),
        "WinUAE pinned archive export",
    )?;
    checked_extract_tar(archive_file.path(), source, None)
}

fn instrument(source: &Path, paths: &BuildPaths) -> Result<(), String> {
    copy_file(&paths.common_probe, &source.join(COMMON_NAME))?;
    copy_file(&paths.winuae_probe, &source.join(PROBE_NAME))?;
    copy_file(&paths.winuae_audio_probe, &source.join(AUDIO_NAME))?;
    super::audio::instrument(&source.join("audio.cpp"), super::AudioEmulator::WinUae)?;
    let cpu = source.join("newcpu.cpp");
    insert_once(&cpu, "#ifndef CPUEMU_13\n", "#include \"rumiga.inc\"\n")?;
    for opcode in [
        "r->ir;\n\n#if DEBUG_CD32CDTVIO",
        "regs.irc;\n#if 0\n\t\t\t\tprevopcode",
    ] {
        insert_once(
            &cpu,
            &format!("r->opcode = {opcode}"),
            "rumiga_ce_dispatch();\n\t\t\t\t",
        )?;
    }
    let custom = source.join("custom.cpp");
    insert_once(
        &custom,
        "if (normal) {\n\t\tif (savestate_check())",
        "\n    extern void rumiga_boundary(uae_u32);\n    if (normal) rumiga_boundary(vsync_counter + 1);\n    ",
    )?;
    insert_once(
        &custom,
        "bool frameok = framewait();",
        "\n    extern void rumiga_video(uae_u32);\n    rumiga_video(vsync_counter);\n    ",
    )?;
    Ok(())
}

fn configure(source: &Path, build_dir: &Path) -> Result<(), String> {
    let disabled = [
        "QT_UI",
        "INTEGRATED_QT_UI",
        "NATIVE_HARDDRIVES",
        "PRINTER_EMULATION",
        "LUA",
        "UAENET_PCAP",
        "FFMPEG",
        "CHD",
    ];
    let mut configure = Command::new("cmake");
    configure
        .args(["-G", "Ninja", "-S"])
        .arg(source)
        .arg("-B")
        .arg(build_dir)
        .arg("-DCMAKE_BUILD_TYPE=Release");
    for key in disabled {
        configure.arg(format!("-DWINUAE_UNIX_WITH_{key}=OFF"));
    }
    if cfg!(target_os = "macos") {
        let output = command_output(
            Command::new("/usr/bin/sw_vers").arg("-productVersion"),
            "macOS version query",
        )?;
        let version = String::from_utf8_lossy(&output).trim().to_owned();
        let parts = version.split('.').take(2).collect::<Vec<_>>().join(".");
        configure.arg(format!("-DCMAKE_OSX_DEPLOYMENT_TARGET={parts}"));
    }
    run_checked(&mut configure, "WinUAE CMake configure")?;
    run_checked(
        Command::new("cmake").arg("--build").arg(build_dir).args([
            "--target",
            "winuae_unix",
            "-j",
            "6",
        ]),
        "WinUAE CMake build",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn fingerprint_tracks_only_build_inputs_and_native_builder_sources() {
        let temp = tempdir().unwrap();
        let root = temp.path();
        let module_dir = root.join("tools/conformance/examples/uae/native");
        fs::create_dir_all(&module_dir).unwrap();
        let common = root.join("common.inc");
        let probe = root.join("probe.inc");
        let audio = root.join("audio.inc");
        let binary = root.join("target/winuae/build/winuae");
        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::write(&common, "common").unwrap();
        fs::write(&probe, "probe").unwrap();
        fs::write(&audio, "audio").unwrap();
        fs::write(&binary, "binary").unwrap();
        for name in ["winuae_build.rs", "audio.rs", "util.rs"] {
            fs::write(module_dir.join(name), "source").unwrap();
        }
        let paths = BuildPaths {
            root: root.to_path_buf(),
            winuae_out: root.join("target/winuae"),
            fsuae_out: root.join("target/fsuae"),
            common_probe: common,
            winuae_probe: probe,
            fsuae_audio_probe: audio.clone(),
            winuae_audio_probe: audio,
        };
        let first = fingerprint(&paths).unwrap();
        fs::write(module_dir.join("winuae.rs"), "non-builder source").unwrap();
        assert_eq!(first, fingerprint(&paths).unwrap());
        fs::write(module_dir.join("winuae_build.rs"), "changed builder").unwrap();
        assert_ne!(first, fingerprint(&paths).unwrap());
    }
}
