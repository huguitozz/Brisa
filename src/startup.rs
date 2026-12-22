use anyhow::{Context, Result};
use std::env;

#[cfg(windows)]
pub fn register(enabled: bool) -> Result<()> {
    use std::{os::windows::process::CommandExt, path::PathBuf, process::Command};
    let reg = PathBuf::from(env::var_os("SystemRoot").context("Falta SystemRoot")?)
        .join("System32/reg.exe");
    let run = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let mut cmd = Command::new(reg);
    cmd.creation_flags(0x08000000);
    if enabled {
        cmd.args([
            "add",
            run,
            "/v",
            "Brisa",
            "/t",
            "REG_SZ",
            "/d",
            &format!("\"{}\" --autostart", env::current_exe()?.display()),
            "/f",
        ]);
    } else {
        cmd.args(["delete", run, "/v", "Brisa", "/f"]);
    }
    let out = cmd.output()?;
    anyhow::ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

#[cfg(not(windows))]
pub fn register(enabled: bool) -> Result<()> {
    use std::{fs, path::PathBuf};
    let home = PathBuf::from(env::var_os("HOME").context("Falta HOME")?);
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let file = config.join("autostart/brisa.desktop");
    let hypr = config.join("hypr/autostart.conf");
    let exe = env::current_exe()?;
    let path = exe.to_str().context("Ruta no válida")?;
    anyhow::ensure!(!path.contains(['\n', '\r']), "Ruta no válida");
    // Omarchy carga autostart.conf directamente, incluso sin un gestor XDG.
    let marker = " # Brisa --autostart";
    if hypr.is_file() && (home.join(".local/share/omarchy").exists() || !enabled) {
        let old = fs::read_to_string(&hypr)?;
        let mut new: String = old
            .split_inclusive('\n')
            .filter(|l| !l.trim_end().ends_with(marker))
            .collect();
        if enabled {
            anyhow::ensure!(
                !path.contains(['$', '#', '\'']),
                "Ruta incompatible con Hyprland"
            );
            if !new.is_empty() && !new.ends_with('\n') {
                new.push('\n');
            }
            new.push_str(&format!("exec-once = '{path}' --autostart{marker}\n"));
        }
        if new != old {
            anyhow::ensure!(
                !hypr.is_symlink(),
                "El archivo de inicio es un enlace simbólico"
            );
            let mut tmp = tempfile::NamedTempFile::new_in(hypr.parent().unwrap())?;
            std::io::Write::write_all(&mut tmp, new.as_bytes())?;
            tmp.as_file()
                .set_permissions(fs::metadata(&hypr)?.permissions())?;
            tmp.persist(&hypr)?;
        }
        if enabled {
            return Ok(());
        }
    }
    if enabled {
        fs::create_dir_all(file.parent().unwrap())?;
        let path = path
            .replace('\\', r"\\\\")
            .replace('"', r#"\\""#)
            .replace('$', r"\\$")
            .replace('`', r"\\`")
            .replace('%', "%%");
        fs::write(
            file,
            format!(
                "[Desktop Entry]\nType=Application\nName=Brisa\nExec=\"{path}\" --autostart\nTerminal=false\n"
            ),
        )?;
    } else if file.exists() {
        fs::remove_file(file)?;
    }
    Ok(())
}

#[cfg(all(test, not(windows)))]
#[test]
fn isolated_session_startup() -> Result<()> {
    use std::{fs, path::PathBuf, process::Command};
    if env::var_os("BRISA_TEST_CHILD").is_none() {
        let tmp = tempfile::tempdir()?;
        let ok = Command::new(env::current_exe()?)
            .args(["--exact", "startup::isolated_session_startup"])
            .env("BRISA_TEST_CHILD", tmp.path())
            .env("HOME", tmp.path())
            .env_remove("XDG_CONFIG_HOME")
            .status()?;
        anyhow::ensure!(ok.success(), "Fallo al registrar el inicio");
        return Ok(());
    }
    let base = PathBuf::from(env::var_os("BRISA_TEST_CHILD").unwrap());
    assert_eq!(env::var_os("HOME").unwrap(), base);
    let entry = base.join(".config/autostart/brisa.desktop");
    register(true)?;
    assert!(fs::read_to_string(&entry)?.contains("--autostart"));
    register(false)?;
    assert!(!entry.exists());
    fs::create_dir_all(base.join(".local/share/omarchy"))?;
    fs::create_dir_all(base.join(".config/hypr"))?;
    let hypr = base.join(".config/hypr/autostart.conf");
    fs::write(&hypr, "# my apps\n")?;
    register(true)?;
    register(true)?;
    assert_eq!(fs::read_to_string(&hypr)?.matches("exec-once").count(), 1);
    register(false)?;
    assert_eq!(fs::read_to_string(&hypr)?, "# my apps\n");
    Ok(())
}
