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
                    _ => self.skip(n.checked_mul(Self::scalar_size(et).ok_or_else(|| anyhow::anyhow!("unknown GGUF type {et}"))?).ok_or_else(|| anyhow::anyhow!("an implausibly large list in the GGUF metadata"))?)?,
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
    let mut kept_text = 0usize;
    for _ in 0..kv_count {
        let key = r.string()?;
        let t = r.u32()?;
        let v = r.value(t, key.ends_with(".head_count_kv"))?;
        // (A file made to fill the memory with long texts: only so much of them is kept.)
        if let Val::S(text) = &v {
            kept_text += text.len();
            if kept_text > 64 << 20 {
                continue;
            }
        }
        if !matches!(v, Val::Other) {
            meta.insert(key, v);
        }
    }
    parse(meta, file_bytes)
}

/// One part of a split model, as far as joining needs to know it.
struct Shard {
    path: std::path::PathBuf,
    version: u32,
    kv_count: u64,
    /// Where its metadata is in the file, and where in it the 16-bit `split.count` value is.
    kv: std::ops::Range<u64>,
    split_count_at: Option<u64>,
    split_no: Option<u64>,
    alignment: u64,
    /// Each tensor: its description without the offset (name, shape, type), and where its data
    /// is, from the start of the file, and how long (with the padding after it).
    tensors: Vec<(Vec<u8>, u64, u64)>,
}

fn pad(n: u64, alignment: u64) -> u64 {
    n.div_ceil(alignment) * alignment
}

fn shard(path: &Path) -> Result<Shard> {
    use std::io::Seek;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let file = File::open(path).with_context(|| format!("cannot open {name}"))?;
    let file_bytes = file.metadata()?.len();
    let mut r = Reader { r: BufReader::with_capacity(1 << 20, file) };
    if &r.bytes::<4>()? != b"GGUF" {
        bail!("{name} is not a GGUF model file");
    }
    let version = r.u32()?;
    let (tensor_count, kv_count) = (r.u64()?, r.u64()?);
    if version < 2 || kv_count > 100_000 || tensor_count > 1_000_000 {
        bail!("{name} is not a model file Locruss can join");
    }
    let kv_start = r.r.stream_position()?;
    let (mut split_count_at, mut split_no, mut alignment) = (None, None, 32u64);
    for _ in 0..kv_count {
        let key = r.string()?;
        let t = r.u32()?;
        if key == "split.count" {
            if t != 2 {
                bail!("{name} is not a part of a split model as llama.cpp writes them");
            }
            split_count_at = Some(r.r.stream_position()?);
        }
        let v = r.value(t, false)?;
        match key.as_str() {
            "split.no" => split_no = v.as_u64(),
            "general.alignment" => alignment = v.as_u64().filter(|a| (1..=1 << 20).contains(a) && a.is_power_of_two()).ok_or_else(|| anyhow::anyhow!("{name} has an invalid alignment"))?,
            _ => {}
        }
    }
    let kv_end = r.r.stream_position()?;
    // The tensors' descriptions: name, number of dimensions, dimensions, type, and then the offset.
    let mut listed: Vec<(Vec<u8>, u64)> = Vec::new();
    for _ in 0..tensor_count {
        let name_len = r.u64()?;
        if name_len > 512 {
            bail!("{name} has an invalid tensor name");
        }
        let mut info = name_len.to_le_bytes().to_vec();
        let mut text = vec![0u8; name_len as usize];
        r.r.read_exact(&mut text)?;
        info.extend_from_slice(&text);
        let dims = r.u32()?;
        if dims > 8 {
            bail!("{name} has a tensor with too many dimensions");
        }
        info.extend_from_slice(&dims.to_le_bytes());
        info.extend_from_slice(&vec![0u8; dims as usize * 8 + 4]);
        let from = info.len() - (dims as usize * 8 + 4);
        r.r.read_exact(&mut info[from..])?;
        listed.push((info, r.u64()?));
    }
    let data_start = pad(r.r.stream_position()?, alignment);
    // Each tensor's data runs up to the next one's (they are written one after the other, each
    // padded to the alignment), and the last one's to the end of the file.
    let data_bytes = file_bytes.checked_sub(data_start).ok_or_else(|| anyhow::anyhow!("{name} is truncated"))?;
    let mut tensors = Vec::with_capacity(listed.len());
    for (i, (info, offset)) in listed.iter().enumerate() {
        let end = listed.get(i + 1).map_or(data_bytes, |next| next.1);
        if offset % alignment != 0 || *offset >= end || end > data_bytes {
            bail!("{name} keeps its tensors in an order Locruss can't join (or it is truncated)");
        }
        tensors.push((info.clone(), data_start + offset, end - offset));
    }
    Ok(Shard { path: path.to_path_buf(), version, kv_count, kv: kv_start..kv_end, split_count_at, split_no, alignment, tensors })
}

/// Joins the parts of a split model (`name-00001-of-0000N.gguf`, in order) into one file, the
/// way llama.cpp's own tool does: the first part's metadata (with the count of parts set to 0),
/// the descriptions of all tensors, then their data. The weights are only copied, never looked
/// at. With `delete_parts`, each part is removed once it is in the joined file, so the disk
/// never has to hold the model twice. `progress` is told the bytes written so far.
pub fn merge(parts: &[std::path::PathBuf], out: &Path, delete_parts: bool, progress: &mut dyn FnMut(u64), cancel: &std::sync::atomic::AtomicBool) -> Result<()> {
    use std::io::{Seek, SeekFrom, Write};
    if parts.len() < 2 {
        bail!("a split model has at least two parts");
    }
    let shards = parts.iter().map(|p| shard(p)).collect::<Result<Vec<_>>>()?;
    let first = &shards[0];
    for (i, s) in shards.iter().enumerate() {
        if s.version != first.version || s.alignment != first.alignment || s.split_no != Some(i as u64) {
            bail!("the parts do not belong together, or are not in order");
        }
    }
    let Some(split_count_at) = first.split_count_at else { bail!("the first part does not say it is part of a split model") };
    let alignment = first.alignment;
    let total_tensors: u64 = shards.iter().map(|s| s.tensors.len() as u64).sum();
    if first.kv.end - first.kv.start > 1 << 30 {
        bail!("the model's metadata is implausibly large");
    }
    let mut to = std::io::BufWriter::with_capacity(4 << 20, File::create(out).context("cannot write to the models folder")?);
    let written = std::cell::Cell::new(0u64);
    let put = |to: &mut std::io::BufWriter<File>, bytes: &[u8]| -> Result<()> {
        to.write_all(bytes).context("cannot write to the models folder (is the disk full?)")?;
        written.set(written.get() + bytes.len() as u64);
        Ok(())
    };
    // The header, and the first part's metadata with `split.count` set to 0.
    put(&mut to, b"GGUF")?;
    put(&mut to, &first.version.to_le_bytes())?;
    put(&mut to, &total_tensors.to_le_bytes())?;
    put(&mut to, &first.kv_count.to_le_bytes())?;
    {
        let mut from = File::open(&first.path)?;
        from.seek(SeekFrom::Start(first.kv.start))?;
        let mut meta = vec![0u8; (first.kv.end - first.kv.start) as usize];
        from.read_exact(&mut meta)?;
        let at = (split_count_at - first.kv.start) as usize;
        meta.get_mut(at..at + 2).ok_or_else(|| anyhow::anyhow!("the first part's metadata is damaged"))?.copy_from_slice(&[0, 0]);
        put(&mut to, &meta)?;
    }
    // Every tensor's description, with its new place.
    let mut offset = 0u64;
    for (info, _, len) in shards.iter().flat_map(|s| &s.tensors) {
        put(&mut to, info)?;
        put(&mut to, &offset.to_le_bytes())?;
        offset = offset.checked_add(pad(*len, alignment)).ok_or_else(|| anyhow::anyhow!("the model is implausibly large"))?;
    }
    let zeros = vec![0u8; alignment as usize];
    let gap = (pad(written.get(), alignment) - written.get()) as usize;
    put(&mut to, &zeros[..gap])?;
    // The data, part by part.
    let mut buf = vec![0u8; 4 << 20];
    for s in &shards {
        let mut from = File::open(&s.path).with_context(|| format!("cannot read {}", s.path.display()))?;
        for (_, at, len) in &s.tensors {
            from.seek(SeekFrom::Start(*at))?;
            let mut left = *len;
            while left > 0 {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return Err(crate::download::Cancelled.into());
                }
                let n = left.min(buf.len() as u64) as usize;
                from.read_exact(&mut buf[..n]).context("a part is shorter than it says")?;
                put(&mut to, &buf[..n])?;
                left -= n as u64;
                progress(written.get());
            }
            let gap = (pad(*len, alignment) - len) as usize;
            put(&mut to, &zeros[..gap])?;
        }
        drop(from);
        if delete_parts {
            // What was copied is on the disk before its source goes.
            to.flush().context("cannot write to the models folder (is the disk full?)")?;
            to.get_ref().sync_data()?;
            let _ = std::fs::remove_file(&s.path);
        }
    }
    to.flush().context("cannot write to the models folder (is the disk full?)")?;
    to.get_ref().sync_all()?;
    Ok(())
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

    /// A part of a split model: `tensors` as (name, data), each padded to 32 bytes.
    fn part(no: u16, count: u16, tensors: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = b"GGUF".to_vec();
        b.extend(3u32.to_le_bytes());
        b.extend((tensors.len() as u64).to_le_bytes());
        b.extend(3u64.to_le_bytes());
        kv_u32(&mut b, "llama.block_count", 2);
        for (k, v) in [("split.no", no), ("split.count", count)] {
            s(&mut b, k);
            b.extend(2u32.to_le_bytes());
            b.extend(v.to_le_bytes());
        }
        let mut at = 0u64;
        for (name, data) in tensors {
            s(&mut b, name);
            b.extend(1u32.to_le_bytes());
            b.extend((data.len() as u64).to_le_bytes());
            b.extend(24u32.to_le_bytes()); // one byte an element
            b.extend(at.to_le_bytes());
            at += pad(data.len() as u64, 32);
        }
        b.resize(pad(b.len() as u64, 32) as usize, 0);
        for (_, data) in tensors {
            b.extend(*data);
            b.resize(pad(b.len() as u64, 32) as usize, 0);
        }
        b
    }

    #[test]
    fn the_parts_of_a_split_model_are_joined() {
        let dir = std::env::temp_dir().join(format!("locruss-merge-test-{}", crate::attach::new_id().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b): (Vec<u8>, Vec<u8>) = ((1..=40).collect(), (100..=131).collect());
        let parts = [dir.join("m-00001-of-00002.gguf"), dir.join("m-00002-of-00002.gguf")];
        std::fs::write(&parts[0], part(0, 2, &[("tok", &a), ("w1", b"abc")])).unwrap();
        std::fs::write(&parts[1], part(1, 2, &[("w2", &b)])).unwrap();
        let out = dir.join("joined.gguf");
        let stop = std::sync::atomic::AtomicBool::new(false);
        let mut seen = 0;
        merge(&parts, &out, false, &mut |n| seen = n, &stop).unwrap();
        // What one file holding all three tensors looks like, with the count of parts at 0.
        assert_eq!(std::fs::read(&out).unwrap(), part(0, 0, &[("tok", &a), ("w1", b"abc"), ("w2", &b)]));
        assert!(seen > 0 && parts[0].exists());
        // Parts in the wrong order, one part alone, and a part cut short are refused.
        assert!(merge(&[parts[1].clone(), parts[0].clone()], &out, false, &mut |_| {}, &stop).is_err());
        assert!(merge(&parts[..1], &out, false, &mut |_| {}, &stop).is_err());
        let whole = std::fs::read(&parts[1]).unwrap();
        std::fs::write(&parts[1], &whole[..whole.len() - 40]).unwrap();
        assert!(merge(&parts, &out, false, &mut |_| {}, &stop).is_err());
        std::fs::write(&parts[1], &whole).unwrap();
        // With `delete_parts`, the parts are gone once they are in the joined file.
        merge(&parts, &out, true, &mut |_| {}, &stop).unwrap();
        assert!(!parts[0].exists() && !parts[1].exists() && std::fs::metadata(&out).unwrap().len() > 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Developer check against llama.cpp's own tool: joins the parts named in LOCRUSS_MERGE_PARTS
    /// (separated by `;`) into LOCRUSS_MERGE_OUT, to be compared with what the tool wrote.
    #[test]
    #[ignore]
    fn trial_merge_real_parts() {
        let parts: Vec<std::path::PathBuf> = std::env::var("LOCRUSS_MERGE_PARTS").unwrap().split(';').map(Into::into).collect();
        let out = std::path::PathBuf::from(std::env::var("LOCRUSS_MERGE_OUT").unwrap());
        merge(&parts, &out, false, &mut |_| {}, &std::sync::atomic::AtomicBool::new(false)).unwrap();
        println!("TRIAL joined {} parts into {} bytes", parts.len(), std::fs::metadata(&out).unwrap().len());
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
