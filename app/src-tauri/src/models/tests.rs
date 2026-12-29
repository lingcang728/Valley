use super::download::{Source, Transfer};
use super::*;
use std::io::Cursor;
use tauri::Url;

const DATA: &[u8] = b"GGUF synthetic test fixture";
fn fixture() -> Artifact {
    Artifact {
        dir: "portable".into(),
        bytes: DATA.len() as u64,
        sha: "5bbcdf28065b132ab07a825dcbe78908f60421ced1d410e62ec160c509b160d9".into(),
        url: "https://huggingface.co/test/resolve/fixed/test.gguf".into(),
        modelscope: None,
    }
}

#[test]
fn manifest_is_pinned_and_sources_cannot_be_injected() {
    for id in [Model::Asr] {
        let spec = id.artifact();
        assert!(spec.filename().ends_with(".gguf"));
        assert_eq!(Path::new(spec.filename()).components().count(), 1);
        assert_eq!(spec.sha.len(), 64);
        assert!(spec.sha.bytes().all(|b| b.is_ascii_hexdigit()));
        for source in [Source::HuggingFace, Source::ModelScope] {
            let Ok(address) = source.url(spec) else {
                assert!(matches!((id, source), (Model::Asr, Source::ModelScope)));
                continue;
            };
            assert!(source.accepts(&Url::parse(address).unwrap()));
            let (rev, filename) = address.split_once("/resolve/").unwrap().1.split_once('/').unwrap();
            assert_eq!(rev.len(), 40);
            assert!(rev.bytes().all(|b| b.is_ascii_hexdigit()));
            assert_eq!(filename, spec.filename());
        }
    }
    assert!(Source::ModelScope.url(Model::Asr.artifact()).is_err());
    assert!(matches!(serde_json::from_str::<Source>("\"huggingface\""), Ok(Source::HuggingFace)));
    assert!(matches!(serde_json::from_str::<Source>("\"modelscope\""), Ok(Source::ModelScope)));
    assert!(serde_json::from_str::<Model>("\"../../file\"").is_err());
    assert!(serde_json::from_str::<Source>("\"https://example.com\"").is_err());
}

#[test]
fn only_selected_https_origins_and_their_cdn_redirects_are_accepted() {
    let hf = Source::HuggingFace;
    let cn = Source::ModelScope;
    assert!(hf.accepts(&Url::parse("https://us.aws.cdn.hf.co/path").unwrap()));
    assert!(cn.accepts(&Url::parse("https://cdn-lfs-cn-1.modelscope.cn/path").unwrap()));
    assert!(!hf.accepts(&Url::parse("https://modelscope.cn/path").unwrap()));
    for address in [
        "http://huggingface.co/file",
        "https://huggingface.co.evil.invalid/",
        "https://foo@modelscope.cn/",
        "https://huggingface.co:8080/",
        "https://notmodelscope.cn/",
        "https://127.0.0.1/",
        "file:///C:/local.bin",
    ] {
        let url = Url::parse(address).unwrap();
        assert!(!hf.accepts(&url) && !cn.accepts(&url));
    }
}

#[test]
fn installation_is_bounded_verified_and_never_replaces_an_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let asset = fixture();
    let path = cache_path(dir.path(), &asset, false).unwrap();
    assert!(!path.parent().unwrap().exists(), "read-only checks must not create directories");
    assert_eq!(cache_path(dir.path(), &asset, true).unwrap(), path);
    let slot = Slot::default();
    let transfer = &slot.transfer;
    assert_eq!(slot.inspect(&path, &asset, false, false).unwrap(), Weight::Missing);
    transfer.begin(Source::HuggingFace).unwrap();
    assert!(transfer.begin(Source::HuggingFace).is_err());
    transfer.install(DATA, &path, &asset).unwrap();
    transfer.cancel(); // A cancel racing after commit does not mislabel a completed install.
    transfer.finish(Ok(()));
    assert_eq!(transfer.snapshot().received, asset.bytes);
    assert!(transfer.snapshot().error.is_none());
    assert_eq!(slot.inspect(&path, &asset, false, false).unwrap(), Weight::Installed);
    assert!(transfer.install(DATA, &path, &asset).is_err());
    assert_eq!(fs::read(&path).unwrap(), DATA);

    fs::write(&path, vec![b'x'; DATA.len()]).unwrap();
    assert_eq!(slot.inspect(&path, &asset, true, false).unwrap(), Weight::Different);
    assert!(transfer.install(DATA, &path, &asset).is_err());
    assert_eq!(fs::read(&path).unwrap(), vec![b'x'; DATA.len()]);
    fs::write(&path, b"incomplete").unwrap();
    assert_eq!(slot.inspect(&path, &asset, false, false).unwrap(), Weight::Invalid);
}

#[test]
fn wrong_size_hash_and_interruption_leave_no_staged_or_visible_file() {
    let dir = tempfile::tempdir().unwrap();
    let asset = fixture();
    let path = cache_path(dir.path(), &asset, true).unwrap();
    let transfer = Transfer::default();
    for bytes in [vec![], vec![b'x'; DATA.len()], vec![b'y'; DATA.len() + 1]] {
        transfer.begin(Source::HuggingFace).unwrap();
        transfer.finish(transfer.install(Cursor::new(bytes), &path, &asset));
        assert!(transfer.snapshot().error.is_some());
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 0);
    }
    struct Broken<R>(R);
    impl<R: Read> Read for Broken<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.0.read(buf)?;
            if n == 0 {
                Err(io::ErrorKind::UnexpectedEof.into())
            } else {
                Ok(n)
            }
        }
    }
    transfer.begin(Source::HuggingFace).unwrap();
    assert!(transfer.install(Broken(DATA), &path, &asset).is_err());
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 0);
}

struct AtEof<F>(Cursor<&'static [u8]>, F);
impl<F: Fn()> Read for AtEof<F> {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(dst)?;
        if n == 0 {
            (self.1)();
        }
        Ok(n)
    }
}

#[test]
fn cancellation_or_racing_creator_just_before_publish_does_not_clobber() {
    let dir = tempfile::tempdir().unwrap();
    let asset = fixture();
    let path = cache_path(dir.path(), &asset, true).unwrap();
    let transfer = Transfer::default();
    transfer.begin(Source::HuggingFace).unwrap();
    let input = AtEof(Cursor::new(DATA), || {
        assert!(!path.exists());
        transfer.cancel();
    });
    transfer.finish(transfer.install(input, &path, &asset));
    assert!(!transfer.snapshot().active);
    assert_eq!(transfer.snapshot().error.as_deref(), Some("已取消下载"));
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 0);
    transfer.begin(Source::HuggingFace).unwrap();
    let input = AtEof(Cursor::new(DATA), || fs::write(&path, b"another process").unwrap());
    assert!(transfer.install(input, &path, &asset).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"another process");
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn model_presence_does_not_imply_runtime_is_present() {
    let dir = tempfile::tempdir().unwrap();
    for id in [Model::Asr] {
        let missing = id.missing_engine(dir.path());
        assert_eq!(missing.len(), 12);
        for name in ["msvcp140.dll","vcruntime140.dll","vcruntime140_1.dll"] {assert!(missing.contains(&name));}
        assert!(missing.contains(&"cublas64_12.dll"));
    }
    let base = dir.path().join("transcribe.cpp/transcribe-native-windows-x86_64-cuda");
    fs::create_dir_all(&base).unwrap();
    for name in Model::Asr.missing_engine(dir.path()) {
        fs::write(base.join(name), b"fixture").unwrap();
    }
    assert!(Model::Asr.missing_engine(dir.path()).is_empty());
}

#[test]
fn same_name_same_size_local_variant_is_preserved_and_only_verified_download_takes_priority() {
    let dir = tempfile::tempdir().unwrap();
    let asset = fixture();
    let slot = Slot::default();
    let portable = dir.path().join(asset.filename());
    let target = cache_path(dir.path(), &asset, true).unwrap();
    let status = || slot.status_at(&asset, target.clone(), portable.clone(), vec!["transcribe.dll"], true).unwrap();
    let original = vec![b'x'; DATA.len()];
    fs::write(&portable, &original).unwrap();
    let variant = status();
    assert_eq!(variant.weight, Weight::Different);
    assert_eq!(variant.path, portable);
    assert!(!variant.managed && !variant.blocked);
    slot.transfer.begin(Source::HuggingFace).unwrap();
    slot.transfer.finish(slot.transfer.install(DATA, &target, &asset));
    let installed = status();
    assert_eq!(installed.weight, Weight::Installed);
    assert!(installed.managed && !installed.blocked);
    assert_eq!(installed.path, target);
    assert_eq!(installed.missing_engine, ["transcribe.dll"]);
    assert_eq!(fs::read(&portable).unwrap(), original);
    fs::write(&target, &original).unwrap();
    let corrupt = status();
    assert!(corrupt.blocked && !corrupt.managed);
    assert_eq!(corrupt.path, portable);
    assert_ne!(corrupt.weight, Weight::Installed);
}

#[test]
fn blocked_cache_path_is_not_replaced_by_a_directory() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("models");
    fs::write(&path, b"keep").unwrap();
    assert!(cache_path(dir.path(), &fixture(), true).is_err());
    assert_eq!(fs::read(path).unwrap(), b"keep");
}

#[test]
fn portable_gguf_variant_with_different_size_is_accepted_as_different() {
    let dir = tempfile::tempdir().unwrap();
    let asset = fixture();
    let slot = Slot::default();
    let portable = dir.path().join(asset.filename());
    fs::write(&portable, b"GGUF another quantization build").unwrap();
    assert_eq!(slot.inspect(&portable, &asset, true, true).unwrap(), Weight::Different);
    fs::write(&portable, b"not a gguf file").unwrap();
    assert_eq!(slot.inspect(&portable, &asset, true, true).unwrap(), Weight::Invalid);
}

#[cfg(windows)]
#[test]
fn directory_junction_local_data_works_and_dangling_junction_fails() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real-local");
    fs::create_dir(&real).unwrap();
    let link = dir.path().join("local-junction");
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(&real)
        .status()
        .unwrap();
    assert!(status.success());
    let asset = fixture();
    let target = cache_path(&link, &asset, false).unwrap();
    assert_eq!(target, link.join("models").join(asset.filename()));
    assert_eq!(cache_path(&link, &asset, true).unwrap(), target);
    assert!(real.join("models").is_dir());

    fs::remove_dir_all(&real).unwrap();
    assert!(cache_path(&link, &asset, false).is_err());
    assert!(cache_path(&link, &asset, true).is_err());
}
