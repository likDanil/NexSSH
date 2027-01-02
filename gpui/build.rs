#[path = "build/settings.rs"]
mod settings;
use std::{collections::BTreeMap, env, fs, path::PathBuf};
fn block<'a>(source: &'a str, start: &str, end: &str) -> &'a str {
    source
        .split_once(start)
        .expect(start)
        .1
        .split_once(end)
        .expect(end)
        .0
}
#[path = "../explorer/build_support.rs"]
mod explorer_package;
fn main() {
    // Unoptimized GPUI builders have large frames for nested Stable UI elements.
    if env::var("CARGO_CFG_TARGET_ENV").as_deref()==Ok("msvc") && env::var("PROFILE").as_deref()==Ok("debug") {
        println!("cargo:rustc-link-arg-bin=nexssh-gpui=/STACK:16777216");
    }
    // Both sides of the Rust ABI must use this very build of the host rlib.
    for path in ["src", "Cargo.lock", "Cargo.toml", "../core/src", "../extensions/engine/src", "../extensions/sdk/src"] {
        println!("cargo:rerun-if-changed={path}");
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("direct_stamp.rs"), format!("{stamp}u128")).unwrap();
    explorer_package::embed(env!("CARGO_PKG_VERSION"));
    println!("cargo:rustc-check-cfg=cfg(nexssh_s3)");
    println!("cargo:rustc-cfg=nexssh_s3");
    println!("cargo::rerun-if-changed=../desktop/tauri.conf.json");
    println!("cargo::rerun-if-env-changed=NEXSSH_UPDATER_PUBLIC_KEY");
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string("../desktop/tauri.conf.json").unwrap()).unwrap();
    let key = env::var("NEXSSH_UPDATER_PUBLIC_KEY").unwrap_or_else(|_| {
        config["plugins"]["updater"]["pubkey"]
            .as_str()
            .unwrap()
            .to_owned()
    });
    assert!(
        !key.contains(['\r', '\n']),
        "Updater public key must be base64 on one line"
    );
    println!("cargo::rustc-env=NEXSSH_UPDATER_PUBLIC_KEY={key}");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=../desktop/icons/icon.ico");
        tauri_winres::WindowsResource::new()
            .set_icon("../desktop/icons/icon.ico")
            .set("ProductName", "NexSSH")
            .set("FileDescription", "NexSSH GPUI")
            .compile()
            .unwrap();
    }
    println!("cargo:rerun-if-changed=../ui/src/lib/highlight.ts");
    let icons_path = "../ui/src/lib/components/Icon.svelte";
    let palettes_path = "../ui/src/lib/themes.ts";
    for path in [icons_path, palettes_path] {
        println!("cargo:rerun-if-changed={path}");
    }

    let names = ["light", "graphite", "black", "navy"];
    let source = fs::read_to_string(icons_path).unwrap();
    let icons: Vec<_> = block(&source, "const ICONS: Record<string, string> = {", "  };")
        .lines()
        .filter_map(|line| {
            let (name, svg) = line.trim().split_once(": '")?;
            Some((name, svg.strip_suffix("',")?))
        })
        .collect();

    fs::create_dir_all(out.join("icons")).unwrap();
    let mut assets = String::new();
    for (name, contents) in icons.iter().chain([
        &("extensions", r#"<path d="M4 5h5a3 3 0 1 1 6 0h4v5a3 3 0 1 1 0 6v4h-5a3 3 0 1 0-6 0H4v-5a3 3 0 1 0 0-6Z"/>"#),
        &("layers", r#"<path d="m3 7 9-5 9 5-9 5zM3 12l9 5 9-5M3 17l9 5 9-5"/>"#),
        &("tiles", r#"<rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/>"#),
        &("play", r#"<path d="M6 4.5q0-2 2-1l12 7.5q1.5 1 0 2L8 20.5q-2 1-2-1Z"/>"#),
        &(
            "info",
            r#"<circle cx="12" cy="12" r="9"/><path d="M12 11v5M12 7.5h.01"/>"#,
        ),
        &("back", r#"<path d="M20 12H4m7-7-7 7 7 7"/>"#),
        &(
            "bell",
            r#"<path d="M5 10a7 7 0 0 1 14 0v4l2 3H3l2-3zM10 20a2.3 2.3 0 0 0 4 0"/>"#,
        ),
    ]) {
        let stroke = if name.starts_with("win") {
            "1.2"
        } else {
            "1.8"
        };
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"black\" stroke-width=\"{stroke}\" stroke-linecap=\"round\" stroke-linejoin=\"round\">{}</svg>",
            contents.replace("currentColor", "black")
        );

        fs::write(out.join("icons").join(format!("{name}.svg")), svg).unwrap();
        assets.push_str(&format!("\"nex/{name}.svg\" => Some(include_bytes!(concat!(env!(\"OUT_DIR\"),\"/icons/{name}.svg\")).as_slice()),\n"));
    }
    fs::write(
        out.join("assets.rs"),
        format!("match path {{ {assets} _=>None }}"),
    )
    .unwrap();

    let source = fs::read_to_string(palettes_path).unwrap();
    let mut previews = String::from("[");
    for line in block(&source, "export const THEMES: ThemeMeta[] = [", "];").lines() {
        if let Some((_, colors)) = line.split_once("preview: [") {
            let colors = colors
                .split_once(']')
                .unwrap()
                .0
                .replace("'#", "0x")
                .replace("'", "");
            previews.push_str(&format!("[{colors}],"));
        }
    }
    previews.push(']');
    fs::write(out.join("previews.rs"), previews).unwrap();
    let parse = |name: &str| -> BTreeMap<String, String> {
        let marker = if name == "darkAnsi" {
            "const darkAnsi = {".to_owned()
        } else {
            format!("const {name}: ITheme = {{")
        };
        block(&source, &marker, "};")
            .lines()
            .filter_map(|line| {
                let (key, value) = line.trim().split_once(": '#")?;
                Some((key.to_owned(), value.strip_suffix("',")?.to_owned()))
            })
            .collect()
    };
    let dark = parse("darkAnsi");
    let keys = [
        "background",
        "foreground",
        "black",
        "red",
        "green",
        "yellow",
        "blue",
        "magenta",
        "cyan",
        "white",
        "brightBlack",
        "brightRed",
        "brightGreen",
        "brightYellow",
        "brightBlue",
        "brightMagenta",
        "brightCyan",
        "brightWhite",
    ];
    let mut rust = String::from(
        "// Generated from ui/src/lib/themes.ts.\npub const PALETTES: [[u32; 18]; 4] = [\n",
    );
    for name in names {
        let mut palette = if name == "graphite" || name == "black" {
            dark.clone()
        } else {
            BTreeMap::new()
        };
        palette.extend(parse(name));
        rust.push_str("    [");
        for key in keys {
            rust.push_str(&format!("0x{},", palette[key]));
        }
        rust.push_str("],\n");
    }
    rust.push_str("];\n");
    fs::write(out.join("terminal_palettes.rs"), rust).unwrap();

    settings::generate(&out);
}
