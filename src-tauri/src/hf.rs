//! Adding a model from a Hugging Face link: understand the link, list the repository's GGUF
//! files with their size and how well each fits this PC, and describe the chosen one as a
//! custom model (downloaded and checked like the built-in ones).

use std::sync::LazyLock;

use anyhow::{bail, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::engine::Build;
use crate::hardware::Hardware;
use crate::models::{self, CatalogModel, Fit, RepoFile};
use crate::paths::Paths;

const GB: f64 = 1024.0 * 1024.0 * 1024.0;
/// Room for the context and working buffers on top of the file itself (same rule as the
/// built-in list); the exact amount is computed from the file once it is downloaded.
pub const OVERHEAD_GB: f64 = 1.5;

#[derive(Debug, PartialEq)]
pub struct Link {
    pub repo: String,
    /// A specific file, when the link points at one.
    pub file: Option<String>,
    /// From links like `hf.co/owner/repo:Q4_K_M`.
    pub quant: Option<String>,
}

/// Accepts `https://huggingface.co/owner/repo`, `…/tree/main`, `…/blob/main/file.gguf`,
/// `…/resolve/main/file.gguf`, `hf.co/owner/repo:Q4_K_M` and plain `owner/repo`.
pub fn parse_link(input: &str) -> Result<Link> {
    let mut s = input.trim().trim_end_matches('/').to_string();
    for prefix in ["https://", "http://", "www."] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_string();
        }
    }
    let s = s.strip_prefix("huggingface.co/").or_else(|| s.strip_prefix("hf.co/")).unwrap_or(&s).to_string();
    let s = s.split(['?', '#']).next().unwrap_or("");
    let parts: Vec<&str> = s.split('/').collect();
    if parts.len() < 2 {
        bail!("Paste a Hugging Face model link, like https://huggingface.co/owner/model-GGUF");
    }
    let (owner, mut name) = (parts[0], parts[1].to_string());
    let mut quant = None;
    if let Some((n, q)) = name.clone().split_once(':') {
        name = n.to_string();
        quant = Some(q.to_uppercase());
    }
    static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*$").unwrap());
    if !NAME.is_match(owner) || !NAME.is_match(&name) || matches!(owner, "datasets" | "spaces" | "docs" | "models") {
        bail!("That doesn't look like a Hugging Face model link (expected huggingface.co/owner/model)");
    }
    // …/blob/<branch>/<path> or …/resolve/<branch>/<path>
    let file = match parts.get(2) {
        Some(&"blob") | Some(&"resolve") if parts.len() > 4 => Some(parts[4..].join("/")),
        _ => None,
    }
    .filter(|f| f.to_lowercase().ends_with(".gguf"));
    Ok(Link { repo: format!("{owner}/{name}"), file, quant })
}

/// "Llama-3.2-3B-Instruct-Q4_K_M.gguf" → "Q4_K_M"; "gpt-oss-20b-mxfp4.gguf" → "MXFP4".
pub fn quant_of(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    let stem = file.strip_suffix(".gguf").or_else(|| file.strip_suffix(".GGUF")).unwrap_or(file);
    static Q: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|[-_.])((?:UD-)?(?:I?Q\d[A-Z0-9_]*|MXFP4[A-Z0-9_]*|BF16|F16|F32|FP16))$").unwrap()
    });
    Q.captures(stem).map(|c| c[1].to_uppercase()).unwrap_or_else(|| stem.to_string())
}

static SPLIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)-\d{5}-of-\d{5}\.gguf$").unwrap());

/// Old ARM-only formats (Q4_0_4_4, Q4_0_4_8, Q4_0_8_8) that current llama.cpp no longer loads.
fn unsupported_format(quant: &str) -> bool {
    static OLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^Q4_0_\d_\d$").unwrap());
    OLD.is_match(quant)
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(90).collect()
}

/// Readable and unique: repo + quantization, plus a short fingerprint of the exact file path
/// (one repository can hold, say, a 7B and a 13B file with the same quantization).
pub fn custom_id(repo: &str, path: &str) -> String {
    use sha2::{Digest, Sha256};
    let h: String = Sha256::digest(format!("{repo}/{path}").as_bytes()).iter().take(3).map(|b| format!("{b:02x}")).collect();
    format!("hf-{}-{h}", slug(&format!("{repo}-{}", quant_of(path))))
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct HfFile {
    pub path: String,
    pub quant: String,
    pub size_bytes: u64,
    pub need_gb: f64,
    pub fit: Fit,
    pub fit_note: String,
    pub recommended: bool,
    /// Set when this exact file was already added (its model id).
    pub added_as: Option<String>,
    #[serde(skip)]
    pub sha256: Option<String>,
    /// For a model published in several files: how many (shown in the list), and the parts.
    pub part_count: usize,
    #[serde(skip)]
    pub parts: Vec<models::Part>,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Lookup {
    pub repo: String,
    pub license: Option<String>,
    pub files: Vec<HfFile>,
    /// Files of split models that could not be offered (a part is missing or has no fingerprint).
    pub split_files_skipped: usize,
    /// The file the link pointed at, if any.
    pub preselect: Option<String>,
    /// Repository version (commit) the listing comes from; files are later downloaded from it.
    pub revision: Option<String>,
    /// The repository's vision add-on, if it has one (the model can then see images).
    pub mmproj: Option<models::Projector>,
}

#[derive(Deserialize)]
struct RepoInfo {
    #[serde(default)]
    sha: Option<String>,
    #[serde(default)]
    gated: serde_json::Value,
    #[serde(default, rename = "cardData")]
    card: Option<serde_json::Value>,
    #[serde(default)]
    tags: Vec<String>,
}

pub async fn lookup(
    http: &reqwest::Client,
    input: &str,
    paths: &Paths,
    hw: &Hardware,
    build: Option<&Build>,
) -> Result<Lookup> {
    let link = parse_link(input)?;
    let repo = &link.repo;

    let resp = http
        .get(format!("https://huggingface.co/api/models/{repo}"))
        .send()
        .await
        .context("cannot reach Hugging Face")?;
    if !resp.status().is_success() {
        bail!("Model {repo} was not found on Hugging Face. Check the link (private models are not supported).");
    }
    let info: RepoInfo = resp.json().await?;
    if !matches!(info.gated, serde_json::Value::Bool(false) | serde_json::Value::Null) {
        bail!(
            "{repo} requires accepting its license and logging in on Hugging Face, which Locruss doesn't support. \
             Look for a GGUF version by another publisher (search \"{} GGUF\").",
            repo.rsplit('/').next().unwrap_or(repo)
        );
    }
    // Pin the listing (and later the download) to the repository's current version.
    let pinned = info.sha.clone().filter(|s| s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit()));
    let revision = pinned.clone().unwrap_or_else(|| "main".into());
    let license = info
        .card
        .as_ref()
        .and_then(|c| c.get("license"))
        .and_then(|l| l.as_str().map(str::to_string))
        .or_else(|| info.tags.iter().find_map(|t| t.strip_prefix("license:").map(str::to_string)));

    let files: Vec<RepoFile> = http
        .get(format!("https://huggingface.co/api/models/{repo}/tree/{revision}?recursive=true"))
        .send()
        .await
        .context("cannot reach Hugging Face")?
        .error_for_status()
        .context("could not list the model's files")?
        .json()
        .await?;

    let ggufs: Vec<&RepoFile> = files
        .iter()
        .filter(|f| f.kind == "file" && f.path.to_lowercase().ends_with(".gguf"))
        .filter(|f| !f.path.rsplit('/').next().unwrap_or("").to_lowercase().starts_with("mmproj"))
        .collect();
    // Very large models come in several files: each complete set is offered as one model.
    let sets = split_sets(&ggufs, pinned.is_some());
    let split_files_skipped = ggufs.iter().filter(|f| SPLIT.is_match(&f.path)).count() - sets.iter().map(|s| s.len()).sum::<usize>();
    // A vision add-on: prefer 16-bit (best size/quality), and only with a published fingerprint.
    let mmproj = ["f16", "bf16", "f32", ""].iter().find_map(|pref| {
        files.iter().find(|f| {
            let name = f.path.rsplit('/').next().unwrap_or("").to_lowercase();
            f.kind == "file"
                && name.starts_with("mmproj")
                && name.ends_with(&format!("{pref}.gguf"))
                && f.sha256().is_some()
        })
    });
    let mmproj = mmproj.map(|f| models::Projector {
        file: f.path.clone(),
        sha256: f.sha256().unwrap_or_default(),
        download_gb: (f.bytes() as f64 / GB * 10.0).round() / 10.0,
    });
    let added: Vec<CatalogModel> = models::custom(paths);

    let experts = is_moe(repo);
    let mut out: Vec<HfFile> = ggufs
        .into_iter()
        .filter(|f| !SPLIT.is_match(&f.path) && !unsupported_format(&quant_of(&f.path)))
        .map(|f| {
            let size = f.bytes();
            let need = size as f64 / GB + OVERHEAD_GB;
            let (fit, fit_note) = models::fit(need, hw, build, experts);
            HfFile {
                quant: quant_of(&f.path),
                added_as: added.iter().find(|m| m.repo == *repo && m.file.as_deref() == Some(&f.path)).map(|m| m.id.clone()),
                path: f.path.clone(),
                size_bytes: size,
                need_gb: (need * 10.0).round() / 10.0,
                fit,
                fit_note,
                part_count: 0,
                parts: vec![],
                recommended: false,
                sha256: f.sha256(),
            }
        })
        .collect();
    out.extend(sets.into_iter().filter(|set| !unsupported_format(&quant_of(&unsplit(&set[0].file)))).map(|set| {
        let size = set.iter().fold(0u64, |a, p| a.saturating_add(p.bytes));
        let need = size as f64 / GB + OVERHEAD_GB;
        let (fit, fit_note) = models::fit(need, hw, build, experts);
        let first = set[0].file.clone();
        HfFile {
            quant: quant_of(&unsplit(&first)),
            added_as: added.iter().find(|m| m.repo == *repo && m.file.as_deref() == Some(&first)).map(|m| m.id.clone()),
            path: first,
            size_bytes: size,
            need_gb: (need * 10.0).round() / 10.0,
            fit,
            fit_note,
            part_count: set.len(),
            parts: set,
            recommended: false,
            sha256: None,
        }
    }));
    if out.is_empty() {
        bail!(if split_files_skipped > 0 {
            "This model is only available split into several files, and a part is missing or can't be verified. Try a smaller version of it.".to_string()
        } else {
            format!(
                "{repo} has no GGUF files. Locruss needs models in GGUF format: search Hugging Face for \"{} GGUF\".",
                repo.rsplit('/').next().unwrap_or(repo)
            )
        });
    }
    out.sort_by_key(|f| f.size_bytes);

    // Quality first when the PC handles it: a higher-quality size when it is still an easy fit, the
    // usual balance of quality and size when the PC is busier.
    const WHEN_EASY: [&str; 4] = ["Q8_0", "Q6_K", "Q5_K_M", "Q4_K_M"];
    const BALANCED: [&str; 6] = ["Q4_K_M", "Q4_K_S", "Q5_K_M", "IQ4_XS", "MXFP4", "Q4_0"];
    // An ordinary model that can fit in the graphics card should: a bigger size that spills into normal
    // memory is slower, whatever its rating.
    let smallest_fits_card = out.first().is_some_and(|f| models::card_holds(f.need_gb, hw, build));
    let stays_on_card = |need: f64| experts || !smallest_fits_card || models::card_holds(need, hw, build);
    let pick = WHEN_EASY
        .iter()
        .find_map(|q| out.iter().position(|f| f.fit == Fit::Low && stays_on_card(f.need_gb) && f.quant == *q))
        .or_else(|| BALANCED.iter().find_map(|q| out.iter().position(|f| f.fit.comfortable() && stays_on_card(f.need_gb) && f.quant == *q)))
        .or_else(|| out.iter().rposition(|f| f.fit.comfortable() && stays_on_card(f.need_gb)))
        .or_else(|| BALANCED.iter().find_map(|q| out.iter().position(|f| f.fit.comfortable() && f.quant == *q)))
        .or_else(|| out.iter().rposition(|f| f.fit.comfortable()));
    if let Some(i) = pick {
        out[i].recommended = true;
    }

    let preselect = link
        .file
        .filter(|p| out.iter().any(|f| &f.path == p))
        .or_else(|| link.quant.and_then(|q| out.iter().find(|f| f.quant == q).map(|f| f.path.clone())));
    Ok(Lookup { repo: repo.clone(), license, files: out, split_files_skipped, preselect, revision: pinned, mmproj })
}

/// Mixture-of-experts models (e.g. "30B-A3B", gpt-oss, Mixtral), going by the repository name: they
/// stay fast when partly in normal memory.
/// "dir/Name-Q4_K_M-00001-of-00003.gguf" → "dir/Name-Q4_K_M.gguf".
fn unsplit(path: &str) -> String {
    SPLIT.replace(path, ".gguf").to_string()
}

/// The complete sets of split files in a repository: every part from 1 to N present, each with a
/// published fingerprint, in order. Only when the listing is pinned to a version.
fn split_sets(ggufs: &[&RepoFile], pinned: bool) -> Vec<Vec<models::Part>> {
    static NUMBERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)-(\d{5})-of-(\d{5})\.gguf$").unwrap());
    let mut sets: std::collections::BTreeMap<(String, usize), Vec<(usize, &RepoFile)>> = Default::default();
    for f in ggufs.iter().filter(|_| pinned) {
        let Some(c) = NUMBERS.captures(&f.path) else { continue };
        let (Ok(i), Ok(n)) = (c[1].parse::<usize>(), c[2].parse::<usize>()) else { continue };
        sets.entry((unsplit(&f.path).to_lowercase(), n)).or_default().push((i, *f));
    }
    sets.into_iter()
        .filter_map(|((_, n), mut files)| {
            files.sort_by_key(|(i, _)| *i);
            let complete = (2..=200).contains(&n) && files.len() == n && files.iter().enumerate().all(|(k, (i, f))| *i == k + 1 && f.sha256().is_some());
            complete.then(|| files.iter().map(|(_, f)| models::Part { file: f.path.clone(), sha256: f.sha256().unwrap_or_default(), bytes: f.bytes() }).collect())
        })
        .collect()
}

fn is_moe(repo: &str) -> bool {
    static MOE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)(-a\d+(\.\d+)?b|moe|gpt-oss|mixtral)").expect("valid regex"));
    MOE.is_match(repo)
}

/// Describes one file from a lookup as a custom model.
pub fn to_model(
    repo: &str,
    revision: Option<&str>,
    license: Option<&str>,
    f: &HfFile,
    mmproj: Option<models::Projector>,
) -> CatalogModel {
    let short = repo.rsplit('/').next().unwrap_or(repo);
    let short = short.strip_suffix("-GGUF").or_else(|| short.strip_suffix("-gguf")).unwrap_or(short);
    let gb = f.size_bytes as f64 / GB;
    CatalogModel {
        // A split set never shares its ID with a single file of the same name in the same repository.
        id: custom_id(repo, &if f.parts.is_empty() { f.path.clone() } else { format!("parts/{}", unsplit(&f.path)) }),
        name: format!("{short} · {}", f.quant),
        repo: repo.to_string(),
        quant: Some(f.quant.clone()),
        download_gb: (gb * 10.0).round() / 10.0,
        need_gb: f.need_gb,
        gpu_score: 0, // never recommended automatically
        cpu_score: 0,
        vision_score: None,
        coding_score: None,
        notes: format!("Added from huggingface.co/{repo}"),
        license: license.unwrap_or("See the model page").to_string(),
        file: Some(f.path.clone()),
        revision: revision.map(str::to_string),
        sha256: f.sha256.clone(),
        // Parts only with a pinned version (they could not be verified otherwise).
        parts: if revision.is_some() { f.parts.clone() } else { vec![] },
        custom: true,
        moe: is_moe(repo),
        // Only with a pinned version, like the model file.
        mmproj: mmproj.filter(|_| revision.is_some()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_models_are_offered_only_as_complete_verified_sets() {
        let file = |path: &str, sha: bool| RepoFile {
            kind: "file".into(),
            path: path.into(),
            size: 10,
            lfs: sha.then(|| models::Lfs { oid: "a".repeat(64), size: 1000 }),
        };
        let files = [
            file("big-Q4_K_M-00002-of-00003.gguf", true),
            file("big-Q4_K_M-00001-of-00003.gguf", true),
            file("big-Q4_K_M-00003-of-00003.gguf", true),
            file("big-Q8_0-00001-of-00002.gguf", true), // part 2 is missing
            file("dir/other-Q6_K-00001-of-00002.gguf", true),
            file("dir/other-Q6_K-00002-of-00002.gguf", false), // no fingerprint
            file("small-Q4_K_M.gguf", true),
        ];
        let refs: Vec<&RepoFile> = files.iter().collect();
        let sets = split_sets(&refs, true);
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].iter().map(|p| p.file.as_str()).collect::<Vec<_>>(), ["big-Q4_K_M-00001-of-00003.gguf", "big-Q4_K_M-00002-of-00003.gguf", "big-Q4_K_M-00003-of-00003.gguf"]);
        assert_eq!(sets[0].iter().map(|p| p.bytes).sum::<u64>(), 3000);
        // Without a pinned version nothing split is offered.
        assert!(split_sets(&refs, false).is_empty());
        assert_eq!(unsplit("dir/Name-Q4_K_M-00001-of-00003.gguf"), "dir/Name-Q4_K_M.gguf");
        assert_eq!(quant_of(&unsplit("big-Q4_K_M-00001-of-00003.gguf")), "Q4_K_M");
        // The model's ID does not depend on which part number is in the name, and is a safe file name.
        let id = custom_id("owner/Big-GGUF", &unsplit("big-Q4_K_M-00001-of-00003.gguf"));
        assert!(models::valid_id(&id) && !id.contains("00001"), "{id}");
        // As `to_model` builds it: short even for long names, and not the ID of a single file of the same name.
        let long = "huihui-ai_Llama-3.3-70B-Instruct-abliterated-Q8_0-00001-of-00003.gguf";
        let split = custom_id("bartowski/huihui-ai_Llama-3.3-70B-Instruct-abliterated-GGUF", &format!("parts/{}", unsplit(long)));
        let single = custom_id("bartowski/huihui-ai_Llama-3.3-70B-Instruct-abliterated-GGUF", &unsplit(long));
        assert!(models::valid_id(&split) && split != single && split.contains("q8-0"), "{split}");
    }

    #[test]
    fn understands_links() {
        let l = parse_link("https://huggingface.co/bartowski/Llama-3.2-3B-Instruct-GGUF").unwrap();
        assert_eq!((l.repo.as_str(), l.file, l.quant), ("bartowski/Llama-3.2-3B-Instruct-GGUF", None, None));

        let l = parse_link("huggingface.co/bartowski/Llama-3.2-3B-Instruct-GGUF/tree/main/").unwrap();
        assert_eq!(l.repo, "bartowski/Llama-3.2-3B-Instruct-GGUF");

        let l = parse_link("https://huggingface.co/unsloth/Qwen3-8B-GGUF/blob/main/Qwen3-8B-Q4_K_M.gguf?download=true").unwrap();
        assert_eq!(l.file.as_deref(), Some("Qwen3-8B-Q4_K_M.gguf"));

        let l = parse_link("https://huggingface.co/unsloth/Qwen3-8B-GGUF/resolve/main/sub/dir/x-Q8_0.gguf").unwrap();
        assert_eq!(l.file.as_deref(), Some("sub/dir/x-Q8_0.gguf"));

        let l = parse_link("hf.co/unsloth/Qwen3-8B-GGUF:q4_k_m").unwrap();
        assert_eq!((l.repo.as_str(), l.quant.as_deref()), ("unsloth/Qwen3-8B-GGUF", Some("Q4_K_M")));

        assert_eq!(parse_link("unsloth/Qwen3-8B-GGUF").unwrap().repo, "unsloth/Qwen3-8B-GGUF");
        for bad in ["", "hello", "https://example.com", "https://huggingface.co/datasets/x", "a/b c"] {
            assert!(parse_link(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn reads_quantization_from_file_names() {
        assert_eq!(quant_of("Llama-3.2-3B-Instruct-Q4_K_M.gguf"), "Q4_K_M");
        assert_eq!(quant_of("gpt-oss-20b-mxfp4.gguf"), "MXFP4");
        assert_eq!(quant_of("model.Q8_0.gguf"), "Q8_0");
        assert_eq!(quant_of("Qwen3-30B-A3B-UD-Q4_K_XL.gguf"), "UD-Q4_K_XL");
        assert_eq!(quant_of("folder/Llama-IQ4_XS.gguf"), "IQ4_XS");
        assert_eq!(quant_of("phi-3-mini-f16.gguf"), "F16");
        assert_eq!(quant_of("weird-name.gguf"), "weird-name");
        assert!(unsupported_format(&quant_of("Llama-Q4_0_4_8.gguf")));
        assert!(!unsupported_format(&quant_of("Llama-Q4_0.gguf")));
    }

    #[test]
    fn ids_are_safe_and_stable() {
        let id = custom_id("bartowski/Llama-3.2-3B-Instruct-GGUF", "Llama-3.2-3B-Instruct-Q4_K_M.gguf");
        assert!(id.starts_with("hf-bartowski-llama-3-2-3b-instruct-gguf-q4-k-m-"), "{id}");
        assert_eq!(id, custom_id("bartowski/Llama-3.2-3B-Instruct-GGUF", "Llama-3.2-3B-Instruct-Q4_K_M.gguf"));
        assert!(crate::models::valid_id(&id));
        // same quantization, different files: different ids
        assert_ne!(custom_id("o/r", "7B/model-Q4_K_M.gguf"), custom_id("o/r", "13B/model-Q4_K_M.gguf"));
    }

    /// Uses the internet: `cargo test --lib -- --ignored live_lookup --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_lookup() {
        let http = reqwest::Client::builder().user_agent("Locruss-test").build().unwrap();
        let paths = Paths::new(std::env::temp_dir().join("locruss-hf-test"));
        let hw = crate::hardware::detect();
        let build = crate::engine::find("llama-vulkan");
        let l = lookup(&http, "https://huggingface.co/bartowski/Llama-3.2-3B-Instruct-GGUF", &paths, &hw, build).await.unwrap();
        println!("{} license={:?} split_skipped={}", l.repo, l.license, l.split_files_skipped);
        for f in &l.files {
            println!("  {:<10} {:>6.2} GB {:?}{}", f.quant, f.size_bytes as f64 / GB, f.fit, if f.recommended { "  <- recommended" } else { "" });
        }
        assert!(l.files.iter().any(|f| f.recommended));
        assert!(l.files.iter().all(|f| f.sha256.is_some()));
        let gated = lookup(&http, "meta-llama/Llama-3.2-3B-Instruct", &paths, &hw, build).await.unwrap_err();
        println!("gated: {gated}");
        let missing = lookup(&http, "nobody/does-not-exist-xyz", &paths, &hw, build).await.unwrap_err();
        println!("missing: {missing}");
    }
}
