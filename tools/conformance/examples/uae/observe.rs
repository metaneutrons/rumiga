//! Instrument selected translation units in a disposable build area.
//! The baseline binary and its source directory stay immutable.
use super::{read, run, taps, write};
use std::path::{Path, PathBuf};
use std::process::Command;

pub enum Tap {
    Before(&'static str, &'static str),
    After(&'static str, &'static str),
}

pub fn replace(
    body: &mut String,
    key: &str,
    count: usize,
    replacement: &str,
) -> Result<(), String> {
    let found = body.matches(key).count();
    if found != count {
        return Err(format!(
            "Expected {count} occurrences of {key:?}, found {found}"
        ));
    }
    *body = body.replace(key, replacement);
    Ok(())
}

fn apply(body: &mut String, changes: &[Tap]) -> Result<(), String> {
    for change in changes {
        match change {
            Tap::Before(k, v) => replace(body, k, 1, &format!("{v}{k}"))?,
            Tap::After(k, v) => replace(body, k, 1, &format!("{k}{v}"))?,
        }
    }
    Ok(())
}

fn marker(kind: &str, address: &str) -> String {
    format!(
        "if (get_cycles()/CYCLE_UNIT < 290) fprintf(stderr, \"M2 %llu {kind} %08x %d\\n\", (unsigned long long)(get_cycles()*8/CYCLE_UNIT), (unsigned)({address}), (int)ce020_cycle_remainder);\n"
    )
}

fn strobes(body: &mut String, ext: &str, code: &str) -> Result<(), String> {
    for mode in ["read", "write"] {
        let start = body
            .find(&format!(
                "wait_cpu_cycle_{mode}{ext}(uaecptr addr, int mode"
            ))
            .ok_or("Missing CPU wait")?;
        let key = "dma_cycle(&ipl);";
        let end = body[start..].find(key).ok_or("Missing DMA strobe")? + start + key.len();
        body.insert_str(end, code);
    }
    Ok(())
}

fn instrument(suite: &str, unit: &str, body: &mut String) -> Result<(), String> {
    match (suite, unit) {
        ("windows", "newcpu") => {
            let dispatch = "rumiga_ce_dispatch();";
            replace(
                body,
                dispatch,
                2,
                &format!("{}{dispatch}", marker("pc", "m68k_getpc()")),
            )?;
            let miss = "start_020_cycle_prefetch(opcode);";
            replace(body, miss, 1, &format!("{miss}{}", marker("miss", "addr")))?;
            replace(
                body,
                "// cache hit\n\t\tregs.cacheholdingaddr020",
                3,
                &format!("{}regs.cacheholdingaddr020", marker("hit", "addr")),
            )?;
        }
        ("windows", "custom") => {
            for extension in ["", "_ce020"] {
                strobes(body, extension, &marker("strobe", "addr"))?;
            }
        }
        ("interrupts", "custom") => {
            let mark = |kind: &str, address: &str| {
                format!(
                    "if (get_cycles()/CYCLE_UNIT < 1800) fprintf(stderr, \"M3 %llu {kind} %x\\n\", (unsigned long long)(get_cycles()*8/CYCLE_UNIT), (unsigned)({address}));\n"
                )
            };
            let key = "void event_doint_delay_do_ext(uae_u32 v)\n{";
            replace(body, key, 1, &format!("{key}\n{}", mark("ext", "v")))?;
            strobes(body, "", &mark("bus", "addr"))?;
        }
        ("tod-ack", "events") => {
            if !body.contains("event2max = 2;") {
                return Err("Unexpected event allocator initialization".into());
            }
            replace(body, "event2next = 0;", 1, "event2next = 1;")?;
        }
        ("slow", "newcpu") => (), // Only the profile assertion in rumiga.inc changes.
        (_, "newcpu") => {
            // A repeated PC alone cannot identify STOP. Only observe the CE 68000 hook.
            apply(
                body,
                &[Tap::Before(
                    "rumiga_ce_dispatch();\n\t\t\t\tr->opcode = r->ir;",
                    r#"
                static int last_stop = -1;
                if (!pixel_mode && !complete && last_stop != r->stopped) {
                    last_stop = r->stopped;
                    fprintf(stderr, "POLL %u %d\n", dispatches, last_stop);
                }
                "#,
                )],
            )?;
        }
        _ => {
            let changes = taps::win(suite, unit);
            if changes.is_empty() {
                return Err(format!("Missing {suite} taps for {unit}"));
            }
            apply(body, changes)?;
        }
    }
    Ok(())
}

fn units(suite: &str) -> Result<&'static [&'static str], String> {
    match suite {
        "interrupts" => Ok(&["cia", "custom", "newcpu"]),
        "windows" => Ok(&["newcpu", "custom"]),
        "audio" => Ok(&["audio", "custom"]),
        "copper" | "sprites" => Ok(&["custom"]),
        "disk" => Ok(&["disk", "custom"]),
        "blocks" => Ok(&["disk", "custom", "newcpu"]),
        "ports" => Ok(&["cia"]),
        "bitplanes" | "blitter" => Ok(&["custom", "blitter"]),
        "boot" => Ok(&["cia", "newcpu"]),
        "keyboard_mcu" => Ok(&["kbmcu/keyboard_mcu_6500_1", "cia", "custom", "newcpu"]),
        "tod-ack" => Ok(&["events"]),
        "slow" => Ok(&["newcpu"]),
        _ => Err(format!("No observer for {suite}")),
    }
}

fn position(argv: &[String], flag: &str) -> Result<usize, String> {
    argv.iter()
        .position(|a| a == flag)
        .ok_or_else(|| format!("Missing {flag} in Ninja command"))
}

pub fn win(root: &Path, dir: &Path, suite: &str) -> Result<PathBuf, String> {
    let build = root.join("build");
    let source = root.join("src");
    let mut command = Command::new("ninja");
    let output = run(command
        .current_dir(&build)
        .args(["-t", "commands", "winuae"]))?;
    let commands = String::from_utf8(output.stdout).map_err(|e| e.to_string())?;
    let mut link = shell_words::split(commands.lines().last().ok_or("Missing link command")?)
        .map_err(|e| e.to_string())?;
    if link.len() < 5 || link[..2] != [":", "&&"] || link[link.len() - 2..] != ["&&", ":"] {
        return Err("Unexpected Ninja link command".into());
    }
    link.truncate(link.len() - 2);
    link.drain(..2);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    for &unit in units(suite)? {
        let obj = format!("CMakeFiles/winuae_core.dir/{unit}.cpp.o");
        let src = source.join(format!("{unit}.cpp"));
        let copy = dir.join(src.file_name().ok_or("Missing source name")?);
        let mut body = read(&src)?;
        instrument(suite, unit, &mut body)?;
        write(&copy, body)?;
        let compile_rule = commands
            .lines()
            .find(|line| line.contains(&format!("{obj} -c ")))
            .ok_or_else(|| format!("Missing Ninja compile rule for {unit}"))?;
        let args = shell_words::split(compile_rule).map_err(|e| e.to_string())?;
        let end = position(&args, "-MD")?;
        let output = dir.join(format!("{unit}.o"));
        std::fs::create_dir_all(output.parent().ok_or("Missing object parent")?)
            .map_err(|e| e.to_string())?;
        let mut compile = Command::new(&args[0]);
        compile
            .current_dir(&build)
            .args(&args[1..end])
            .arg("-I")
            .arg(src.parent().ok_or("Missing source parent")?)
            .arg("-c")
            .arg(copy)
            .arg("-o")
            .arg(&output);
        run(&mut compile)?;
        let i = position(&link, &obj)?;
        output
            .to_str()
            .ok_or("Non-UTF8 object path")?
            .clone_into(&mut link[i]);
    }
    let exe = dir.join("winuae");
    let dest = position(&link, "-o")? + 1;
    exe.to_str()
        .ok_or("Non-UTF8 output path")?
        .clone_into(link.get_mut(dest).ok_or("Missing link output")?);
    run(Command::new(&link[0]).args(&link[1..]).current_dir(build))?;
    Ok(exe)
}

pub fn fs(dir: &Path, suite: &str) -> Result<(), String> {
    // The marker precedes redraw. Observe a completed frame immediately before framewait.
    if matches!(suite, "blocks" | "sprites") {
        fs(dir, "denise")?;
    }
    let mut found = false;
    for unit in ["cia", "custom", "blitter", "disk"] {
        let changes = taps::fs(suite, unit);
        if !changes.is_empty() {
            let path = dir.join(format!("{unit}.cpp"));
            let mut body = read(&path)?;
            apply(&mut body, changes)?;
            write(&path, body)?;
            found = true;
        }
    }
    if !found {
        return Err(format!("Missing FS-UAE hooks for {suite}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_observers_are_rejected() {
        let mut source = String::from("event2max = 2; event2next = 0;");
        assert!(instrument("tod-ack", "events", &mut source.repeat(2)).is_err());
        instrument("tod-ack", "events", &mut source).unwrap();
        assert_eq!(source, "event2max = 2; event2next = 1;");
        assert!(instrument("tod-ack", "events", &mut source).is_err());
    }
}
