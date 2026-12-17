//! What the rater downloads, once, after the user agrees: the LANCET Nano files and the ONNX Runtime library, each from
//! a pinned URL and checked against a pinned SHA-256. Nothing here ships in the installer.

pub const MODEL_NAME: &str = "LANCET Nano";
pub const MODEL_VERSION: &str = "0.6.0";
pub const MODEL_FORMAT: &str = "ettin-hybrid-w8-1";
/// The Hugging Face commit the model files are read from.
#[cfg(test)]
const MODEL_BASE: &str = "https://huggingface.co/fingerthief/lancet-nano/resolve/abcaec3ace31c33f45a142ac9ed982a76888f9da/bundle/model";

/// One file to fetch and check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pinned {
    pub name: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

macro_rules! model_file {
    ($name:literal, $sha:literal, $size:literal) => {
        Pinned {
            name: $name,
            url: concat!(
                "https://huggingface.co/fingerthief/lancet-nano/resolve/abcaec3ace31c33f45a142ac9ed982a76888f9da/bundle/model/",
                $name
            ),
            sha256: $sha,
            size: $size,
        }
    };
}

pub const ENCODER: &str = "encoder-int8.onnx";
pub const TOKENIZER: &str = "tokenizer.json";
pub const MODEL_JSON: &str = "model.json";
pub const HEAD_JSON: &str = "head.json";
pub const HEAD_BIN: &str = "head.bin";

/// The model files, hashes from the bundle's `export.json`.
pub const MODEL_FILES: [Pinned; 5] = [
    model_file!(
        "encoder-int8.onnx",
        "71925e633be0e615a0957f337d5edd6069c149b728a9a8b2e5b735bad2925156",
        153033933
    ),
    model_file!(
        "tokenizer.json",
        "c7a995f78d60cc3c253902f4b5becfe2f9d0b44f78e6e2f81a343a0cb71789e6",
        3583327
    ),
    model_file!(
        "model.json",
        "4e3ef4c870f049fccd5fd2a255cbeebbf6c6bb73db8f1f2599101b926b5196cf",
        1810
    ),
    model_file!(
        "head.json",
        "4457323afcc254e358722028747d493aec18bd99bbe2ee4f2cd41528c2f49fd0",
        1077
    ),
    model_file!(
        "head.bin",
        "5592c6decfb44f3f508b9da4d6ac7e457ef995cd5db59486f5d738c4828055f6",
        1576968
    ),
];

pub const RUNTIME_VERSION: &str = "1.32.0";

/// The ONNX Runtime archive for one platform and the library inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeArchive {
    pub archive: Pinned,
    /// The library's path inside the archive, a real file and not a link.
    pub library: &'static str,
}

macro_rules! runtime {
    ($file:literal, $sha:literal, $size:literal, $lib:literal) => {
        RuntimeArchive {
            archive: Pinned {
                name: $file,
                url: concat!(
                    "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/",
                    $file
                ),
                sha256: $sha,
                size: $size,
            },
            library: $lib,
        }
    };
}

/// The runtime for an OS (`windows`, `macos`, `linux`) and arch (`x86_64`, `aarch64`), as `std::env::consts` names
/// them. Intel Macs have no build of this release, so the feature stays off there.
pub fn runtime_for(os: &str, arch: &str) -> Option<RuntimeArchive> {
    Some(match (os, arch) {
        ("windows", "x86_64") => runtime!(
            "onnxruntime-win-x64-1.32.0.zip",
            "aaa1d04fcf86bd31e84b90bc0cbde80e632bd0720dcc5d8ba05c4fe45c09d127",
            96945131,
            "onnxruntime-win-x64-1.32.0/lib/onnxruntime.dll"
        ),
        ("windows", "aarch64") => runtime!(
            "onnxruntime-win-arm64-1.32.0.zip",
            "5eacf4eb3bee0cc99e280ddef563c90c561de61b1e08809fe648922326e3ce50",
            97544700,
            "onnxruntime-win-arm64-1.32.0/lib/onnxruntime.dll"
        ),
        ("macos", "aarch64") => runtime!(
            "onnxruntime-osx-arm64-1.32.0.tgz",
            "8ddca23f532b9d4fbb279ba9b08dab6c0ac94fdc9aec2eb44a1db7049216c043",
            38721388,
            "onnxruntime-osx-arm64-1.32.0/lib/libonnxruntime.1.32.0.dylib"
        ),
        ("linux", "x86_64") => runtime!(
            "onnxruntime-linux-x64-1.32.0.tgz",
            "bb169b7e374731730d2ae406fb39de7be4b315f413a9132efe896261c31bb503",
            13425244,
            "onnxruntime-linux-x64-1.32.0/lib/libonnxruntime.so.1.32.0"
        ),
        ("linux", "aarch64") => runtime!(
            "onnxruntime-linux-aarch64-1.32.0.tgz",
            "81a46251dd90da4122f4b9ceb4433f836fbc79ee1eddffca7c09033af81a1939",
            11167120,
            "onnxruntime-linux-aarch64-1.32.0/lib/libonnxruntime.so.1.32.0"
        ),
        _ => return None,
    })
}

/// The file name the runtime library is kept under in the rater folder.
pub fn library_file_name(os: &str) -> &'static str {
    match os {
        "windows" => "onnxruntime.dll",
        "macos" => "libonnxruntime.dylib",
        _ => "libonnxruntime.so",
    }
}

/// Bytes to download on this platform, for the consent dialog.
pub fn download_size(os: &str, arch: &str) -> Option<u64> {
    let runtime = runtime_for(os, arch)?;
    Some(runtime.archive.size + MODEL_FILES.iter().map(|f| f.size).sum::<u64>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_urls_come_from_the_pinned_commit() {
        for file in MODEL_FILES {
            assert_eq!(file.url, format!("{MODEL_BASE}/{}", file.name));
            assert_eq!(file.sha256.len(), 64);
        }
    }

    #[test]
    fn every_shipped_platform_but_intel_mac_has_a_runtime() {
        for (os, arch) in [
            ("windows", "x86_64"),
            ("windows", "aarch64"),
            ("macos", "aarch64"),
            ("linux", "x86_64"),
            ("linux", "aarch64"),
        ] {
            let runtime = runtime_for(os, arch).unwrap();
            assert!(runtime.archive.url.ends_with(runtime.archive.name));
            assert!(runtime.library.contains(RUNTIME_VERSION));
        }
        assert!(runtime_for("macos", "x86_64").is_none());
    }

    #[test]
    fn download_size_adds_runtime_and_model() {
        assert!(download_size("linux", "x86_64").unwrap() > 160_000_000);
    }
}
