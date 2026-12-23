//! The model and voice files, each pinned to a revision, a size and a SHA-256. Licences: Silero MIT, Smart Turn
//! BSD-2-Clause, the rest Apache-2.0. Never a Phonon of 40M or more: those are non-commercial.

use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_VOICE: &str = "Miles";

pub const SILERO: &str = "silero-vad-v6.2-F32.gguf";
/// Always F32: quantizing it moved real turn ends from 0.80 to 0.51, and ran slower.
pub const SMART_TURN: &str = "smart-turn-v3.2-F32.gguf";
pub const COHERE_NANO: &str = "cohere-transcribe-2.0-nano-Q8_0.gguf";
pub const PHONON_CONFIG: &str = "phonon-31m-en/config.json";
pub const PHONON_WEIGHTS: &str = "phonon-31m-en/model.q8.gguf";
pub const PHONON_TOKENIZER: &str = "phonon-31m-en/tokenizer.json";
const VOICES_FOLDER: &str = "voices";
const VOICE_EXTENSION: &str = "safetensors";

/// A repository at one commit.
#[derive(Debug)]
struct Source {
    repo: &'static str,
    revision: &'static str,
}

const SILERO_REPO: Source = Source {
    repo: "handy-computer/silero-vad-v6.2-gguf",
    revision: "a9b2d61c20ae4ddf3644edb34969e8185a485448",
};
const SMART_TURN_REPO: Source = Source {
    repo: "handy-computer/smart-turn-v3.2-gguf",
    revision: "c298dfe77553dc2f15a2b2ffee6d256abf96e82a",
};
const COHERE_REPO: Source = Source {
    repo: "handy-computer/cohere-transcribe-2.0-nano-gguf",
    revision: "e964315c3683c5c767418452ccce0819f455ac11",
};
const PHONON_REPO: Source = Source {
    repo: "gradium/phonon-31m-en",
    revision: "0a1604157a6c659480e779361a61f809451d0d49",
};
const VOICES_REPO: Source = Source {
    repo: "gradium/phonon-voices",
    revision: "48cc4f312168a83651a71485b58640f09ad4bc36",
};

/// One file: where it lives under the voice folder, where it comes from, and what it must be.
#[derive(Debug)]
pub struct PinnedFile {
    pub path: &'static str,
    pub sha256: &'static str,
    pub bytes: u64,
    remote: &'static str,
    source: &'static Source,
}

const fn pinned(
    source: &'static Source,
    path: &'static str,
    remote: &'static str,
    bytes: u64,
    sha256: &'static str,
) -> PinnedFile {
    PinnedFile {
        path,
        sha256,
        bytes,
        remote,
        source,
    }
}

/// Speech to text is by far the largest and comes last.
pub static FILES: [PinnedFile; 19] = [
    pinned(
        &SILERO_REPO,
        SILERO,
        SILERO,
        1_241_056,
        "0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6",
    ),
    pinned(
        &SMART_TURN_REPO,
        SMART_TURN,
        SMART_TURN,
        32_075_328,
        "7c3d8410ed81d11380e47eb8bde21b8277573f36827f09ed841b62cce9e4135d",
    ),
    pinned(
        &PHONON_REPO,
        PHONON_CONFIG,
        "config.json",
        4_634,
        "b5d0f88353638370d94035b7d73d7d6577c0554d78f8d7ecfd40490aae39ae85",
    ),
    pinned(
        &PHONON_REPO,
        "phonon-31m-en/generation_config.json",
        "generation_config.json",
        220,
        "ffb086e8f531b10a43bfd17a56069f90b649171a55aae98b5e9a28c8411cffc0",
    ),
    pinned(
        &PHONON_REPO,
        "phonon-31m-en/processor_config.json",
        "processor_config.json",
        747,
        "1ba08d75f0aba95fb494e8264e65e6b3e6b0b50981e1d49f183cb70eed58cfee",
    ),
    pinned(
        &PHONON_REPO,
        "phonon-31m-en/tokenizer_config.json",
        "tokenizer_config.json",
        575,
        "17d12cf8dee2891506648bb1d5657e26fb165263686d0e2ef311513488d6446f",
    ),
    pinned(
        &PHONON_REPO,
        PHONON_TOKENIZER,
        "tokenizer.json",
        277_967,
        "691a00068fa7b989f2f3e5ae5daa2d1a5bb319f2d5360deafcfb19a8bb6e7936",
    ),
    pinned(
        &PHONON_REPO,
        "phonon-31m-en/tokenizer.5.0.0.json",
        "tokenizer.5.0.0.json",
        302_879,
        "28161547feed30fa70e9ce6da0b791835db9c9720683d87f17e0327f01687cc5",
    ),
    pinned(
        &PHONON_REPO,
        "phonon-31m-en/tokenizer.model",
        "tokenizer.model",
        65_045,
        "82e4572006d64d483317074c22c368e87779640b6f3a9dcd07b7caae32b030ce",
    ),
    pinned(
        &PHONON_REPO,
        "phonon-31m-en/default-voice.safetensors",
        "default-voice.safetensors",
        256_136,
        "dc537478eaadc1a5257fcda2e3501ab81e14c111a5d95a5838f350db2afd0f1a",
    ),
    pinned(
        &PHONON_REPO,
        PHONON_WEIGHTS,
        "model.q8.gguf",
        64_512_352,
        "a7d9aad2cd6dc66473f24a08bc6d2939030ef4d751ef82349361fbef3272dbae",
    ),
    pinned(
        &VOICES_REPO,
        "voices/Miles.safetensors",
        "voices/d9XCyhjo4JhkHF1d.safetensors",
        256_136,
        "eab20e4f159b48cfbc01b1885804e24f681f80e7a64f909182763a4e3361bee8",
    ),
    pinned(
        &VOICES_REPO,
        "voices/Easton.safetensors",
        "voices/LMDIYE0Oa377Qh6Z.safetensors",
        256_136,
        "45c582673cb20edb04ddcca2b5a8865ddfb0a82599efadb269021e87d20fbdd4",
    ),
    pinned(
        &VOICES_REPO,
        "voices/Russell.safetensors",
        "voices/_6Aslh2DxfmnRLmP.safetensors",
        256_136,
        "beae9e4030efce0a935fcb0f807dc0784d598bcaa87ad4aacb047436b1eaa411",
    ),
    pinned(
        &VOICES_REPO,
        "voices/Trevor.safetensors",
        "voices/0zLApsZfVLLNaEGl.safetensors",
        256_136,
        "dc1341c8937af5534e6bbcc5c0fc5e7c10312229b59061228074f93683fe2261",
    ),
    pinned(
        &VOICES_REPO,
        "voices/Micah.safetensors",
        "voices/40QrMVgAxFiUnP9f.safetensors",
        256_136,
        "0de1098d1051686a138d068e83ff09deb5053328bc74ec9541a1fdb90bfc24da",
    ),
    pinned(
        &VOICES_REPO,
        "voices/Preston.safetensors",
        "voices/qIxlZ7Ei8KvWlyQH.safetensors",
        256_136,
        "6e04b84d3ae8751b22bca0a4f63936f9cb648f4f2182b2d0788071ea1c0b68a1",
    ),
    pinned(
        &VOICES_REPO,
        "voices/Sterling.safetensors",
        "voices/6MFfc37kq0sBjBjy.safetensors",
        256_136,
        "0447c106505097813fd0101518973934e288341b187adbfb2d0bf9b4c9a0c02e",
    ),
    pinned(
        &COHERE_REPO,
        COHERE_NANO,
        COHERE_NANO,
        527_797_280,
        "2afb16bce03e75f2c25aefc3dbc0eaba8734a98a6ddb3bba50147d6b6fcbcd89",
    ),
];

impl PinnedFile {
    pub fn url(&self) -> String {
        format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            self.source.repo, self.source.revision, self.remote
        )
    }

    pub fn local(&self, root: &Path) -> PathBuf {
        root.join(self.path)
    }

    /// The same file with another name, size and hash, for tests of the download.
    #[cfg(test)]
    pub(crate) fn repinned(&self, path: &'static str, bytes: u64, sha256: &'static str) -> Self {
        pinned(self.source, path, self.remote, bytes, sha256)
    }

    /// There, at its full size. Its hash was checked before it got this name, so status calls need not read it again.
    pub fn is_present(&self, root: &Path) -> bool {
        fs::metadata(self.local(root))
            .is_ok_and(|found| found.is_file() && found.len() == self.bytes)
    }
}

pub fn total_bytes() -> u64 {
    FILES.iter().map(|file| file.bytes).sum()
}

pub fn present_bytes(root: &Path) -> u64 {
    FILES
        .iter()
        .filter(|file| file.is_present(root))
        .map(|file| file.bytes)
        .sum()
}

pub fn missing_files(root: &Path) -> Vec<&'static str> {
    FILES
        .iter()
        .filter(|file| !file.is_present(root))
        .map(|file| file.path)
        .collect()
}

pub fn voice_path(root: &Path, voice: &str) -> PathBuf {
    root.join(VOICES_FOLDER)
        .join(format!("{voice}.{VOICE_EXTENSION}"))
}

/// The voices that can speak now, by name: every voice file in the `voices` folder.
pub fn installed_voices(root: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root.join(VOICES_FOLDER)) else {
        return Vec::new();
    };
    let mut voices: Vec<String> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|extension| extension == VOICE_EXTENSION)
        })
        .filter_map(|path| Some(path.file_stem()?.to_str()?.to_owned()))
        .collect();
    voices.sort();
    voices
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn every_file_is_pinned_to_a_commit_and_a_whole_sha256() {
        for file in &FILES {
            let hex = |text: &str, length: usize| {
                text.len() == length
                    && text
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            };
            assert!(hex(file.sha256, 64), "{}", file.path);
            assert!(hex(file.source.revision, 40), "{}", file.path);
            assert!(file.bytes > 0, "{}", file.path);
            assert!(!file.url().contains("/main/"), "{}", file.url());
        }
        let paths: BTreeSet<_> = FILES.iter().map(|file| file.path).collect();
        assert_eq!(paths.len(), FILES.len());
    }

    #[test]
    fn only_the_licensed_models_are_listed() {
        let named = |word: &str| {
            FILES
                .iter()
                .filter(|file| file.url().contains(word))
                .count()
        };
        assert_eq!(named("parakeet"), 0);
        assert_eq!(named("40m"), 0);
        assert_eq!(named("smart-turn-v3.2-F32"), 1);
        assert_eq!(named("smart-turn"), 1);
        assert_eq!(named("phonon-voices"), 7);
    }

    #[test]
    fn a_file_of_the_wrong_size_is_missing() {
        let folder = tempfile::tempdir().expect("temp");
        let root = folder.path();
        assert_eq!(missing_files(root).len(), FILES.len());
        assert_eq!(present_bytes(root), 0);
        fs::create_dir_all(root.join("phonon-31m-en")).expect("folder");
        let path = root.join("phonon-31m-en/generation_config.json");
        fs::write(&path, [0; 219]).expect("short file");
        assert_eq!(missing_files(root).len(), FILES.len());
        fs::write(&path, [0; 220]).expect("whole file");
        assert_eq!(missing_files(root).len(), FILES.len() - 1);
        assert_eq!(present_bytes(root), 220);
    }

    #[test]
    fn a_voice_is_installed_when_its_file_is_there() {
        let folder = tempfile::tempdir().expect("temp");
        let root = folder.path();
        assert!(installed_voices(root).is_empty());
        fs::create_dir_all(root.join("voices")).expect("folder");
        for name in [
            "Miles.safetensors",
            "Easton.safetensors",
            "Micah.safetensors.part",
        ] {
            fs::write(root.join("voices").join(name), "x").expect("voice");
        }
        assert_eq!(installed_voices(root), ["Easton", "Miles"]);
        assert!(voice_path(root, "Miles").is_file());
    }
}
