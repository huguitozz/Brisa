fn main() {
    println!("cargo:rerun-if-changed=assets/brisa.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let dir = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let rc = dir.join("icon.rc");
    std::fs::write(&rc, "1 ICON \"assets/brisa.ico\"\n").unwrap();
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").unwrap() == "msvc";
    let out = dir.join(if msvc { "icon.res" } else { "icon.o" });
    let status = if msvc {
        std::process::Command::new("rc.exe")
            .arg(format!("/fo{}", out.display()))
            .arg(rc)
            .status()
    } else {
        let windres = if cfg!(windows) {
            "windres"
        } else {
            "x86_64-w64-mingw32-windres"
        };
        std::process::Command::new(windres)
            .args(["-O", "coff", "-i"])
            .arg(rc)
            .arg("-o")
            .arg(&out)
            .status()
    };
    assert!(
        status
            .expect("Se requiere el compilador de recursos de Windows")
            .success()
    );
    println!("cargo:rustc-link-arg={}", out.display());
}
