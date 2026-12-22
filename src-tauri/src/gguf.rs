//! Reads the header of a GGUF model file: the numbers needed to work out how much memory a
//! given context size will take (layers, attention heads, head size, trained context, ...).
//! Only the metadata at the start of the file is read, never the weights.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use anyhow::{bail, Context, Result};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub arch: String,
    pub n_layer: u32,
    /// The longest context the model was trained for; going beyond it gives bad answers.
    pub n_ctx_train: u32,
    /// KV heads per layer (some models vary them per layer).
    pub n_head_kv: Vec<u32>,
    pub key_len: u32,
    pub value_len: u32,
    /// Some models (Gemma 3, gpt-oss) only look at the last N tokens in most layers.
    pub sliding_window: Option<u32>,
    pub file_bytes: u64,
    /// A mixture-of-experts model (only a few experts work per word): it stays fast even when
    /// part of it is kept in normal memory instead of the graphics card.
    pub experts: bool,
    /// The context is kept in the compact form (the "Compact context memory" setting): set by
    /// whoever asks how much memory a context size needs, not read from the file.
    pub compact_kv: bool,
}

#[derive(Debug)]
enum Val {
    U(u64),
    I(i64),
    S(String),
    Arr(Vec<u64>),
    Other,
}

impl Val {
    fn as_u64(&self) -> Option<u64> {
        match self {
            Val::U(v) => Some(*v),
            Val::I(v) if *v >= 0 => Some(*v as u64),
            _ => None,
        }
    }
}

struct Reader<R: Read> {
    r: R,
}

impl<R: Read> Reader<R> {
    fn bytes<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut b = [0u8; N];
        self.r.read_exact(&mut b).context("the model file is truncated or not a GGUF file")?;
        Ok(b)
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.bytes()?))
    }
    fn skip(&mut self, n: u64) -> Result<()> {
        let copied = std::io::copy(&mut (&mut self.r).take(n), &mut std::io::sink())?;
        if copied != n {
            bail!("the model file is truncated");
        }
        Ok(())
    }
    fn string(&mut self) -> Result<String> {
        let n = self.u64()?;
        if n > 16 * 1024 * 1024 { // real metadata strings (e.g. chat templates) are far smaller
            bail!("invalid GGUF string length");
        }
        let mut buf = vec![0u8; n as usize];
        self.r.read_exact(&mut buf)?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    fn scalar_size(t: u32) -> Option<u64> {
        match t {
            0 | 1 | 7 => Some(1),
            2 | 3 => Some(2),
            4 | 5 | 6 => Some(4),
            10 | 11 | 12 => Some(8),
            _ => None,
        }
    }

    fn int(&mut self, t: u32) -> Result<Val> {
        Ok(match t {
            0 => Val::U(self.bytes::<1>()?[0] as u64),
            1 => Val::I(self.bytes::<1>()?[0] as i8 as i64),
            2 => Val::U(u16::from_le_bytes(self.bytes()?) as u64),
            3 => Val::I(i16::from_le_bytes(self.bytes()?) as i64),
            4 => Val::U(self.u32()? as u64),
            5 => Val::I(i32::from_le_bytes(self.bytes()?) as i64),
            10 => Val::U(self.u64()?),
            11 => Val::I(i64::from_le_bytes(self.bytes()?)),
            _ => unreachable!(),
        })
    }

    /// Reads one value. Large arrays (like the tokenizer's vocabulary) are skipped unless
    /// `keep_array` is set and they hold integers.
    fn value(&mut self, t: u32, keep_array: bool) -> Result<Val> {
        match t {
            0..=5 | 10 | 11 => self.int(t),
            6 | 7 | 12 => {
                self.skip(Self::scalar_size(t).unwrap())?;
                Ok(Val::Other)
            }
            8 => Ok(Val::S(self.string()?)),
            9 => {
                let et = self.u32()?;
                let n = self.u64()?;
                let is_int = matches!(et, 0..=5 | 10 | 11);
                if keep_array && is_int && n <= 4096 {
                    let mut v = Vec::with_capacity(n as usize);
                    for _ in 0..n {
                        v.push(self.int(et)?.as_u64().unwrap_or(0));
                    }
                    return Ok(Val::Arr(v));
                }
                match et {
                    8 => {
                        for _ in 0..n {
                            let len = self.u64()?;
                            self.skip(len)?;
                        }
                    }
                    9 => bail!("nested arrays in GGUF metadata are not supported"),
                    _ => self.skip(n * Self::scalar_size(et).ok_or_else(|| anyhow::anyhow!("unknown GGUF type {et}"))?)?,
                }
                Ok(Val::Other)
            }
            _ => bail!("unknown GGUF value type {t}"),
        }
    }
}

pub fn read(path: &Path) -> Result<ModelInfo> {
    let file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let file_bytes = file.metadata()?.len();
    let mut r = Reader { r: BufReader::with_capacity(1 << 20, file) };
    if &r.bytes::<4>()? != b"GGUF" {
        bail!("{} is not a GGUF model file", path.display());
    }
    let version = r.u32()?;
    if version < 2 {
        bail!("this GGUF file is too old (version {version})");
    }
    let _tensors = r.u64()?;
    let kv_count = r.u64()?;
    if kv_count > 100_000 {
        bail!("the model file has an implausible amount of metadata ({kv_count} entries)");
    }

    let mut meta: HashMap<String, Val> = HashMap::new();
    for _ in 0..kv_count {
        let key = r.string()?;
        let t = r.u32()?;
        let v = r.value(t, key.ends_with(".head_count_kv"))?;
        if !matches!(v, Val::Other) {
            meta.insert(key, v);
        }
    }
    parse(meta, file_bytes)
}

fn parse(meta: HashMap<String, Val>, file_bytes: u64) -> Result<ModelInfo> {
    let arch = match meta.get("general.architecture") {
        Some(Val::S(s)) => s.clone(),
        _ => bail!("the model file does not say which architecture it is"),
    };
    let num = |k: &str| meta.get(&format!("{arch}.{k}")).and_then(Val::as_u64);
    let n_layer = num("block_count").context("the model file has no layer count")?;
    // Real models have a few hundred layers at most; a huge value means a damaged or hostile file.
    if n_layer == 0 || n_layer > 4096 {
        bail!("the model file reports an implausible number of layers ({n_layer})");
    }
    let n_layer = n_layer as u32;
    let n_embd = num("embedding_length").unwrap_or(0);
    let n_head = num("attention.head_count").unwrap_or(1).max(1);
    let head_dim = if n_embd > 0 { n_embd / n_head } else { 128 };
    let n_head_kv = match meta.get(&format!("{arch}.attention.head_count_kv")) {
        Some(Val::Arr(v)) if !v.is_empty() => {
            (0..n_layer as usize).map(|i| *v.get(i).unwrap_or(v.last().unwrap()) as u32).collect()
        }
        Some(v) => vec![v.as_u64().unwrap_or(n_head) as u32; n_layer as usize],
        None => vec![n_head as u32; n_layer as usize],
    };
    Ok(ModelInfo {
        compact_kv: false,
        n_ctx_train: num("context_length").unwrap_or(0) as u32,
        key_len: num("attention.key_length").unwrap_or(head_dim) as u32,
        value_len: num("attention.value_length").unwrap_or(head_dim) as u32,
        sliding_window: num("attention.sliding_window").map(|w| w as u32).filter(|w| *w > 0),
        experts: num("expert_count").is_some_and(|n| n > 1),
        n_head_kv,
        n_layer,
        arch,
        file_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(out: &mut Vec<u8>, v: &str) {
        out.extend((v.len() as u64).to_le_bytes());
        out.extend(v.as_bytes());
    }
    fn kv_u32(out: &mut Vec<u8>, k: &str, v: u32) {
        s(out, k);
        out.extend(4u32.to_le_bytes());
        out.extend(v.to_le_bytes());
    }

    #[test]
    fn parses_header_and_skips_vocab() {
        let mut b = b"GGUF".to_vec();
        b.extend(3u32.to_le_bytes());
        b.extend(0u64.to_le_bytes()); // tensors
        b.extend(8u64.to_le_bytes()); // kv count
        s(&mut b, "general.architecture");
        b.extend(8u32.to_le_bytes());
        s(&mut b, "qwen3moe");
        // a vocabulary-like string array that must be skipped
        s(&mut b, "tokenizer.ggml.tokens");
        b.extend(9u32.to_le_bytes());
        b.extend(8u32.to_le_bytes());
        b.extend(3u64.to_le_bytes());
        for t in ["a", "bb", "ccc"] {
            s(&mut b, t);
        }
        kv_u32(&mut b, "qwen3moe.block_count", 48);
        kv_u32(&mut b, "qwen3moe.context_length", 262144);
        kv_u32(&mut b, "qwen3moe.embedding_length", 2048);
        kv_u32(&mut b, "qwen3moe.attention.head_count", 32);
        kv_u32(&mut b, "qwen3moe.attention.head_count_kv", 4);
        kv_u32(&mut b, "qwen3moe.attention.key_length", 128);

        let dir = std::env::temp_dir().join("locruss-gguf-test.gguf");
        std::fs::write(&dir, &b).unwrap();
        let info = read(&dir).unwrap();
        std::fs::remove_file(&dir).ok();
        assert_eq!(info.arch, "qwen3moe");
        assert_eq!(info.n_layer, 48);
        assert_eq!(info.n_ctx_train, 262144);
        assert_eq!(info.n_head_kv, vec![4; 48]);
        assert_eq!((info.key_len, info.value_len), (128, 64)); // value falls back to embd/heads
        assert_eq!(info.sliding_window, None);
    }

    #[test]
    fn rejects_non_gguf() {
        let p = std::env::temp_dir().join("locruss-not-gguf.bin");
        std::fs::write(&p, b"hello world, not a model").unwrap();
        assert!(read(&p).is_err());
        std::fs::remove_file(&p).ok();
    }
}
