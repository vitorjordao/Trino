//! `cargo xtask model bend <models/x|file>` — the deformation test (issue
//! #393): the baked model through a range of motion, its clips and the
//! crossfades between them, as `trino_asset_pipeline::bend` measures it.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use trino_asset_pipeline::bend::{
    BendInput, BendMode, BendOptions, BendReport, RomSpec, analyze, sheet,
};
use trino_asset_pipeline::manifest::ModelDecl;
use trino_asset_pipeline::{Manifest, ModelOptions, Platform, SkinBudget, resolve_source};

pub const USAGE: &str = "xtask: usage:
  cargo xtask model bend <models/name|file.glb|.gltf> [--platform pc|web|n64|3ds] [--clip C | --range [file.rom.ron]]
                         [--pair a:b].. [--sheet out.png] [--json] [--strict]
    Without --clip or --range: the range of motion, every clip and the crossfades.
    --range alone: the range only (the model's own `bend = { range = \"..\" }`, else art/humanoid.rom.ron).
    --pair: `a` must not go into `b` (submesh material, joint, or a glob: coat:leftUpperLeg, sleeve:*LowerArm).
    --strict: exit 1 when something fails.";

struct Args {
    model: String,
    platform: Platform,
    clip: Option<String>,
    range: bool,
    range_file: Option<PathBuf>,
    pairs: Vec<[String; 2]>,
    sheet: Option<PathBuf>,
    json: bool,
    strict: bool,
}

fn parse(args: &[&str]) -> Result<Args, String> {
    let mut a = Args {
        model: String::new(),
        platform: Platform::Pc,
        clip: None,
        range: false,
        range_file: None,
        pairs: Vec::new(),
        sheet: None,
        json: false,
        strict: false,
    };
    let mut it = args.iter().peekable();
    while let Some(&arg) = it.next() {
        let mut value = |what: &str| {
            it.next_if(|v| !v.starts_with("--"))
                .map(|v| v.to_string())
                .ok_or(format!("{arg} needs {what}"))
        };
        match arg {
            "--platform" => {
                let p = value("pc, web, n64 or 3ds")?;
                a.platform = Platform::parse(&p).ok_or(format!("unknown platform `{p}`"))?;
            }
            "--clip" => a.clip = Some(value("a clip's name")?),
            "--range" => {
                a.range = true;
                a.range_file = value("").ok().map(PathBuf::from);
            }
            "--pair" => {
                let p = value("a:b")?;
                let (x, y) = p
                    .split_once(':')
                    .ok_or(format!("--pair `{p}`: write a:b"))?;
                a.pairs.push([x.to_string(), y.to_string()]);
            }
            "--sheet" => a.sheet = Some(value("a .png to write")?.into()),
            "--json" => a.json = true,
            "--strict" => a.strict = true,
            flag if flag.starts_with("--") => return Err(format!("unknown flag `{flag}`")),
            model if a.model.is_empty() => a.model = model.to_string(),
            more => return Err(format!("unexpected `{more}`")),
        }
    }
    if a.model.is_empty() {
        return Err("name a model".into());
    }
    if a.clip.is_some() && a.range {
        return Err("--clip and --range are one or the other".into());
    }
    Ok(a)
}

/// `models/<name>`: its declaration in the manifest.
fn declared(root: &Path, model: &str) -> Result<Option<ModelDecl>, String> {
    let Some(name) = model.strip_prefix("models/") else {
        return Ok(None);
    };
    if Path::new(model).is_file() {
        return Ok(None);
    }
    let mut manifest = Manifest::load(&root.join("assets/manifest.toml"))?;
    match manifest.models.remove(name) {
        Some(decl) => Ok(Some(decl)),
        None => Err(format!("no [models.{name}] in assets/manifest.toml")),
    }
}

fn bend(root: &Path, a: &Args) -> Result<BendReport, String> {
    let decl = declared(root, &a.model)?;
    let mut opts = BendOptions {
        sheet: a.sheet.is_some(),
        ..BendOptions::default()
    };
    opts.pairs = a.pairs.clone();
    let mut notes = Vec::new();
    let input = match &decl {
        Some(d) => {
            let name = &a.model["models/".len()..];
            if !d.bakes_for(a.platform) {
                notes.push(format!(
                    "the manifest does not bake it for {}",
                    a.platform.key()
                ));
            }
            let path = resolve_source(&root.join("assets"), a.platform, &d.file)?;
            BendInput::bake(&path, &d.options_for(a.platform, name))?
        }
        None => {
            notes.push(
                "not in the manifest: baked with `skinning = \"smooth4\"` and `submeshes = true`"
                    .to_string(),
            );
            let bake = ModelOptions {
                smooth: true,
                weights: 4,
                submeshes: true,
                budget: SkinBudget::of(a.platform),
                ..ModelOptions::default()
            };
            BendInput::bake(Path::new(&a.model), &bake)?
        }
    };
    let own = decl.as_ref().and_then(|d| d.bend.as_ref());
    if let Some(own) = own {
        opts = opts.with_decl(own);
        if let Some(l) = &own.limits {
            notes.push(format!("limits of its own: {}", l.reason));
        }
    }
    if let Some(file) = &a.range_file {
        opts.rom = RomSpec::load(file)?;
    } else if let Some(file) = own.and_then(|o| o.range.as_ref()) {
        opts.rom = RomSpec::load(&root.join("assets").join(file))?;
    }
    opts.mode = match &a.clip {
        Some(c) => BendMode::ClipOnly(c.clone()),
        None if a.range => BendMode::RangeOnly,
        None => BendMode::All,
    };
    let mut report = analyze(&input, &opts)?;
    report.warnings.splice(0..0, notes);
    Ok(report)
}

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    let a = match parse(args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("xtask: model bend: {e}\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let done = bend(root, &a).and_then(|report| {
        if let (Some(path), Some(sheet)) = (&a.sheet, &report.sheet) {
            let title = format!("{} on {}", a.model, report.platform);
            sheet::write_sheet_png(path, &title, sheet)?;
        }
        Ok(report)
    });
    match done {
        Ok(report) => {
            if a.json {
                let text = serde_json::to_string(&report).expect("numbers and names");
                println!("{text}");
            } else {
                print!("{}: {}", a.model, report.text());
                if let Some(path) = &a.sheet {
                    println!("  sheet: {}", path.display());
                }
            }
            if a.strict && !report.ok {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(e) => {
            if a.json {
                println!("{}", serde_json::json!({ "ok": false, "error": e }));
            } else {
                eprintln!("error: {e}");
            }
            ExitCode::FAILURE
        }
    }
}
