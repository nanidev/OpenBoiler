
use super::*;

#[test]
fn rejects_traversal_and_absolute_paths() {
    let root = std::env::temp_dir().join("boiler-extract-test");
    std::fs::create_dir_all(&root).expect("tmp");

    // Backslash-separated paths are only traversal/prefix constructs on
    // Windows; on unix hosts they are ordinary relative file names.
    let mut bad: Vec<&str> = vec!["../escape.txt", "a/../../escape.txt", "/etc/passwd"];
    if cfg!(windows) {
        bad.extend_from_slice(&[
            "..\\escape.txt",
            "C:\\Windows\\evil.dll",
            "\\\\server\\share\\evil.dll",
        ]);
    }
    for bad in bad {
        assert!(
            matches!(
                sanitize_entry_path(&root, bad),
                Err(CoreError::PathTraversal(_))
            ),
            "should reject: {bad}"
        );
    }

    let ok = sanitize_entry_path(&root, "bin/game.exe").expect("safe path");
    assert!(ok.starts_with(std::fs::canonicalize(&root).unwrap()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn extracts_zip_and_rejects_symlink_entries() {
    use std::io::Write as _;
    use zip::{write::SimpleFileOptions, ZipWriter};

    let dir = std::env::temp_dir().join("boiler-extract-zip-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp");
    let archive_path = dir.join("game.zip");
    let dest = dir.join("out");

    // Build a valid zip with a nested file.
    {
        let file = std::fs::File::create(&archive_path).expect("create zip");
        let mut zw = ZipWriter::new(file);
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("bin/game.exe", opts).expect("start file");
        zw.write_all(b"MZ-fake-binary").expect("write");
        zw.finish().expect("finish zip");
    }

    extract_archive(&archive_path, &dest, "zip").expect("extract zip");
    let extracted = std::fs::read(dest.join("bin/game.exe")).expect("extracted file");
    assert_eq!(extracted, b"MZ-fake-binary");

    // A zip containing a traversal entry must be rejected at extraction.
    let evil_path = dir.join("evil.zip");
    {
        let file = std::fs::File::create(&evil_path).expect("create evil zip");
        let mut zw = ZipWriter::new(file);
        zw.start_file("../evil.txt", SimpleFileOptions::default())
            .expect("writer allows the name");
        zw.write_all(b"pwned").expect("write");
        zw.finish().expect("finish evil zip");
    }
    let evil_dest = dir.join("evil-out");
    assert!(matches!(
        extract_archive(&evil_path, &evil_dest, "zip"),
        Err(CoreError::PathTraversal(_))
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn extracts_zip_preserving_executable_bit() {
    use std::io::Write as _;
    use zip::{write::SimpleFileOptions, ZipWriter};

    let dir = std::env::temp_dir().join("boiler-extract-zipmode-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp");
    let archive_path = dir.join("game.zip");
    let dest = dir.join("out");

    {
        let file = std::fs::File::create(&archive_path).expect("create zip");
        let mut zw = ZipWriter::new(file);
        // A Linux/macOS game shipped as .zip: the launcher must stay +x.
        let opts = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o755);
        zw.start_file("Xonotic/xonotic.sh", opts)
            .expect("start file");
        zw.write_all(b"#!/bin/sh\n").expect("write");
        zw.finish().expect("finish zip");
    }

    extract_archive(&archive_path, &dest, "zip").expect("extract zip");

    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(dest.join("Xonotic/xonotic.sh"))
        .expect("meta")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o755);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn link_target_validation_allows_internal_and_rejects_escapes() {
    // Benign macOS .framework-style internal relative symlink.
    assert_eq!(
        validate_link_target(
            "Foo.app/Contents/Frameworks/Bar.framework/Headers",
            "Versions/Current/Headers"
        )
        .expect("internal link"),
        "Versions/Current/Headers"
    );
    // Internal links may use `..` as long as they stay inside the root.
    assert!(validate_link_target("a/b/c/link", "../sibling").is_ok());
    // "Foo/Bar" + "../../inside" resolves to "<root>/inside": still internal.
    assert!(validate_link_target("Foo/Bar/link", "../../inside").is_ok());

    // Drive-letter/UNC targets are only absolute on Windows; on unix hosts
    // they parse as ordinary relative names.
    let mut bad: Vec<&str> = vec!["/etc/passwd"];
    if cfg!(windows) {
        bad.extend_from_slice(&["C:\\Windows\\evil.dll", "\\\\server\\share"]);
    }
    for bad in bad {
        assert!(
            matches!(
                validate_link_target("Foo/bar", bad),
                Err(CoreError::PathTraversal(_))
            ),
            "should reject absolute target: {bad}"
        );
    }
    // Relative traversal past the extraction root stays rejected.
    for bad in ["../../../escape", "../../../../out"] {
        assert!(
            matches!(
                validate_link_target("Foo/Bar/link", bad),
                Err(CoreError::PathTraversal(_))
            ),
            "should reject escaping target: {bad}"
        );
    }
}

#[test]
fn zip_with_internal_framework_symlink_extracts_cleanly() {
    use std::io::Write as _;
    use zip::{write::SimpleFileOptions, ZipWriter};

    let dir = std::env::temp_dir().join("boiler-extract-internal-link-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp");
    let archive_path = dir.join("game.zip");
    let dest = dir.join("out");

    {
        let file = std::fs::File::create(&archive_path).expect("create zip");
        let mut zw = ZipWriter::new(file);
        // A real file the framework link eventually points at.
        let opts = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .unix_permissions(0o644);
        zw.start_file(
            "Foo.app/Contents/Frameworks/Bar.framework/Versions/A/lib",
            opts,
        )
        .expect("start file");
        zw.write_all(b"framework-bytes").expect("write");
        // The benign internal symlink: Headers -> Versions/A. `add_symlink`
        // stamps the S_IFLNK mode bits that `unix_permissions()` masks off.
        zw.add_symlink(
            "Foo.app/Contents/Frameworks/Bar.framework/Headers",
            "Versions/A",
            SimpleFileOptions::default(),
        )
        .expect("add symlink");
        zw.finish().expect("finish zip");
    }

    // Extraction must succeed on every platform: unix creates the real
    // relative link; Windows skips unprivileged links without failing.
    extract_archive(&archive_path, &dest, "zip").expect("internal symlink extracts");
    #[cfg(unix)]
    let link = dest.join("Foo.app/Contents/Frameworks/Bar.framework/Headers");
    #[cfg(unix)]
    {
        assert!(
            link.symlink_metadata().is_ok(),
            "symlink entry materialized"
        );
        let target = std::fs::read_link(&link).expect("read link");
        assert_eq!(target, std::path::Path::new("Versions/A"));
    }
    #[cfg(windows)]
    {
        // The regular framework file next to the link always extracts; the
        // link itself materializes only on privileged/Developer-Mode hosts.
        let lib = dest.join("Foo.app/Contents/Frameworks/Bar.framework/Versions/A/lib");
        assert_eq!(
            std::fs::read(&lib).expect("framework file"),
            b"framework-bytes"
        );
    }

    // An escaping symlink in the same position must still be rejected.
    let evil_path = dir.join("evil-link.zip");
    {
        let file = std::fs::File::create(&evil_path).expect("create evil zip");
        let mut zw = ZipWriter::new(file);
        zw.add_symlink(
            "Foo/escape",
            "../../../../evil",
            SimpleFileOptions::default(),
        )
        .expect("add evil symlink");
        zw.finish().expect("finish evil zip");
    }
    let evil_dest = dir.join("evil-link-out");
    assert!(matches!(
        extract_archive(&evil_path, &evil_dest, "zip"),
        Err(CoreError::PathTraversal(_))
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tar_internal_symlink_extracts_and_escaping_is_rejected() {
    use tar::{Builder, EntryType, Header};

    let dir = std::env::temp_dir().join("boiler-extract-tar-link-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp");

    // Benign internal symlink.
    let archive_path = dir.join("game.tar");
    {
        let file = std::fs::File::create(&archive_path).expect("create tar");
        let mut builder = Builder::new(file);
        let mut header = Header::new_gnu();
        header
            .set_path("Foo.app/Frameworks/Bar.framework/Headers")
            .unwrap();
        header.set_entry_type(EntryType::Symlink);
        header.set_link_name("Versions/A").unwrap();
        #[cfg(unix)]
        header.set_mode(0o777);
        header.set_size(0);
        builder
            .append_data(
                &mut header,
                "Foo.app/Frameworks/Bar.framework/Headers",
                &mut std::io::Cursor::new([]),
            )
            .expect("append symlink");
        builder.finish().expect("finish tar");
    }
    let dest = dir.join("out");
    extract_archive(&archive_path, &dest, "tar").expect("internal tar symlink extracts");

    // Escaping symlink must be rejected.
    let evil_path = dir.join("evil.tar");
    {
        let file = std::fs::File::create(&evil_path).expect("create evil tar");
        let mut builder = Builder::new(file);
        let mut header = Header::new_gnu();
        header.set_path("Foo/escape").unwrap();
        header.set_entry_type(EntryType::Symlink);
        header.set_link_name("../../../../evil").unwrap();
        #[cfg(unix)]
        header.set_mode(0o777);
        header.set_size(0);
        builder
            .append_data(&mut header, "Foo/escape", &mut std::io::Cursor::new([]))
            .expect("append");
        builder.finish().expect("finish evil tar");
    }
    let evil_dest = dir.join("evil-out");
    assert!(matches!(
        extract_archive(&evil_path, &evil_dest, "tar"),
        Err(CoreError::PathTraversal(_))
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn extracts_tar_gz_with_exec_bit() {
    use tar::{Builder, Header};

    let dir = std::env::temp_dir().join("boiler-extract-targz-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp");
    let archive_path = dir.join("game.tar.gz");

    {
        let file = std::fs::File::create(&archive_path).expect("create tar.gz");
        let mut gz = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        {
            let mut builder = Builder::new(&mut gz);
            let mut header = Header::new_gnu();
            header.set_path("bin/game").expect("set path");
            header.set_size(4);
            #[cfg(unix)]
            header.set_mode(0o755);
            header.set_entry_type(tar::EntryType::Regular);
            builder
                .append_data(&mut header, "bin/game", &mut std::io::Cursor::new([0u8; 4]))
                .expect("append");
            builder.finish().expect("finish tar");
        }
        gz.finish().expect("finish gz");
    }

    let dest = dir.join("out");
    extract_archive(&archive_path, &dest, "tar.gz").expect("extract tar.gz");
    assert_eq!(
        std::fs::read(dest.join("bin/game")).expect("file"),
        [0u8; 4]
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dest.join("bin/game"))
            .expect("meta")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn extracts_7z_and_rejects_traversal() {
    use sevenz_rust::{SevenZArchiveEntry, SevenZWriter};

    let dir = std::env::temp_dir().join("boiler-extract-7z-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp");

    // Build a valid 7z with a nested file.
    let archive_path = dir.join("game.7z");
    {
        let mut zw = SevenZWriter::create(&archive_path).expect("create 7z");
        let mut entry = SevenZArchiveEntry::new();
        entry.name = "bin/game.exe".to_owned();
        entry.has_stream = true;
        zw.push_archive_entry(
            entry,
            Some(std::io::Cursor::new(b"7z-fake-binary".as_slice())),
        )
        .expect("push file");
        zw.finish().expect("finish 7z");
    }

    let dest = dir.join("out");
    extract_archive(&archive_path, &dest, "7z").expect("extract 7z");
    assert_eq!(
        std::fs::read(dest.join("bin/game.exe")).expect("extracted file"),
        b"7z-fake-binary"
    );

    // A 7z containing a traversal entry must be rejected at extraction.
    let evil_path = dir.join("evil.7z");
    {
        let mut zw = SevenZWriter::create(&evil_path).expect("create evil 7z");
        let mut entry = SevenZArchiveEntry::new();
        entry.name = "../evil.txt".to_owned();
        entry.has_stream = true;
        zw.push_archive_entry(entry, Some(std::io::Cursor::new(b"pwned".as_slice())))
            .expect("push evil file");
        zw.finish().expect("finish evil 7z");
    }
    let evil_dest = dir.join("evil-out");
    assert!(matches!(
        extract_archive(&evil_path, &evil_dest, "7z"),
        Err(CoreError::PathTraversal(_))
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn extracts_tar_xz_and_rejects_traversal() {
    let dir = std::env::temp_dir().join("boiler-extract-tarxz-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp");

    // Build a plain tar in memory, then xz-encode it.
    let mut tar_bytes = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut tar_bytes);
        let mut header = tar::Header::new_gnu();
        header.set_path("bin/game").expect("set path");
        header.set_size(4);
        #[cfg(unix)]
        header.set_mode(0o755);
        header.set_entry_type(tar::EntryType::Regular);
        builder
            .append_data(&mut header, "bin/game", &mut std::io::Cursor::new([0u8; 4]))
            .expect("append");
        builder.finish().expect("finish tar");
    }

    let archive_path = dir.join("game.tar.xz");
    {
        let file = std::fs::File::create(&archive_path).expect("create tar.xz");
        let mut enc = xz2::write::XzEncoder::new(file, 6);
        std::io::Write::write_all(&mut enc, &tar_bytes).expect("xz encode");
        enc.try_finish().expect("finish xz");
    }

    let dest = dir.join("out");
    extract_archive(&archive_path, &dest, "tar.xz").expect("extract tar.xz");
    assert_eq!(
        std::fs::read(dest.join("bin/game")).expect("file"),
        [0u8; 4]
    );

    // The `txz` alias routes to the same decoder.
    let dest2 = dir.join("out-txz");
    extract_archive(&archive_path, &dest2, "txz").expect("extract txz hint");
    assert_eq!(
        std::fs::read(dest2.join("bin/game")).expect("file"),
        [0u8; 4]
    );

    // A symlink escaping the extraction root must be rejected. (The tar
    // crate itself refuses `..` entry paths at build time, so the escape
    // is carried by the link target -- the same guard real tarballs hit.)
    let mut evil_tar = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut evil_tar);
        let mut header = tar::Header::new_gnu();
        header.set_path("Foo/escape").expect("set path");
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_link_name("../../../../evil").expect("link name");
        #[cfg(unix)]
        header.set_mode(0o777);
        header.set_size(0);
        builder
            .append_data(&mut header, "Foo/escape", &mut std::io::Cursor::new([]))
            .expect("append evil");
        builder.finish().expect("finish evil tar");
    }
    let evil_path = dir.join("evil.tar.xz");
    {
        let file = std::fs::File::create(&evil_path).expect("create evil tar.xz");
        let mut enc = xz2::write::XzEncoder::new(file, 6);
        std::io::Write::write_all(&mut enc, &evil_tar).expect("xz encode");
        enc.try_finish().expect("finish xz");
    }
    let evil_dest = dir.join("evil-out");
    assert!(matches!(
        extract_archive(&evil_path, &evil_dest, "tar.xz"),
        Err(CoreError::PathTraversal(_))
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn extracts_tar_bz2_and_rejects_traversal() {
    let dir = std::env::temp_dir().join("boiler-extract-tarbz2-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp");

    let mut tar_bytes = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut tar_bytes);
        let mut header = tar::Header::new_gnu();
        header.set_path("bin/game").expect("set path");
        header.set_size(4);
        #[cfg(unix)]
        header.set_mode(0o755);
        header.set_entry_type(tar::EntryType::Regular);
        builder
            .append_data(&mut header, "bin/game", &mut std::io::Cursor::new([1u8; 4]))
            .expect("append");
        builder.finish().expect("finish tar");
    }

    let archive_path = dir.join("game.tar.bz2");
    {
        let file = std::fs::File::create(&archive_path).expect("create tar.bz2");
        let mut enc = bzip2::write::BzEncoder::new(file, bzip2::Compression::default());
        std::io::Write::write_all(&mut enc, &tar_bytes).expect("bz2 encode");
        enc.try_finish().expect("finish bz2");
    }

    let dest = dir.join("out");
    extract_archive(&archive_path, &dest, "tar.bz2").expect("extract tar.bz2");
    assert_eq!(
        std::fs::read(dest.join("bin/game")).expect("file"),
        [1u8; 4]
    );

    // The `tbz2` alias routes to the same decoder.
    let dest2 = dir.join("out-tbz2");
    extract_archive(&archive_path, &dest2, "tbz2").expect("extract tbz2 hint");
    assert_eq!(
        std::fs::read(dest2.join("bin/game")).expect("file"),
        [1u8; 4]
    );

    // A symlink escaping the extraction root must be rejected (see the
    // tar.xz test for why the escape rides on the link target).
    let mut evil_tar = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut evil_tar);
        let mut header = tar::Header::new_gnu();
        header.set_path("Foo/escape").expect("set path");
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_link_name("../../../../evil").expect("link name");
        #[cfg(unix)]
        header.set_mode(0o777);
        header.set_size(0);
        builder
            .append_data(&mut header, "Foo/escape", &mut std::io::Cursor::new([]))
            .expect("append evil");
        builder.finish().expect("finish evil tar");
    }
    let evil_path = dir.join("evil.tar.bz2");
    {
        let file = std::fs::File::create(&evil_path).expect("create evil tar.bz2");
        let mut enc = bzip2::write::BzEncoder::new(file, bzip2::Compression::default());
        std::io::Write::write_all(&mut enc, &evil_tar).expect("bz2 encode");
        enc.try_finish().expect("finish bz2");
    }
    let evil_dest = dir.join("evil-out");
    assert!(matches!(
        extract_archive(&evil_path, &evil_dest, "tar.bz2"),
        Err(CoreError::PathTraversal(_))
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn inner_archive_unpacks_nested_zip_behind_same_guards() {
    use std::io::Write as _;
    use zip::{write::SimpleFileOptions, ZipWriter};

    let dir = std::env::temp_dir().join("boiler-extract-inner-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp");

    // Build the inner zip first.
    let inner_path = dir.join("inner.zip");
    {
        let file = std::fs::File::create(&inner_path).expect("create inner zip");
        let mut zw = ZipWriter::new(file);
        zw.start_file(
            "engine/data.pak",
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
        )
        .expect("start file");
        zw.write_all(b"inner-payload").expect("write");
        zw.finish().expect("finish inner zip");
    }

    // Wrap it in an outer zip, mimicking a universal bundle.
    let outer_path = dir.join("outer.zip");
    {
        let file = std::fs::File::create(&outer_path).expect("create outer zip");
        let mut zw = ZipWriter::new(file);
        zw.start_file(
            "bundle/inner.zip",
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
        )
        .expect("start file");
        zw.write_all(&std::fs::read(&inner_path).expect("inner bytes"))
            .expect("write");
        zw.finish().expect("finish outer zip");
    }

    // Extract the outer archive, then unpack the declared inner archive.
    let staging = dir.join("staging");
    extract_archive(&outer_path, &staging, "zip").expect("extract outer");
    extract_inner_archive(&staging, "bundle/inner.zip").expect("extract inner");
    assert_eq!(
        std::fs::read(staging.join("engine/data.pak")).expect("inner file"),
        b"inner-payload"
    );

    // A traversal path in the declared inner archive is rejected.
    assert!(matches!(
        extract_inner_archive(&staging, "../evil.zip"),
        Err(CoreError::PathTraversal(_))
    ));
    // A missing declared inner archive fails cleanly.
    assert!(extract_inner_archive(&staging, "bundle/nope.zip").is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn binary_hint_is_rejected_by_the_archive_extractor() {
    // `"binary"` artifacts never reach extraction; the explicit error keeps
    // misrouted calls from falling through to the tar decoder.
    let dir = std::env::temp_dir().join("boiler-extract-binary-hint-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp");
    let fake_exe = dir.join("game.exe");
    std::fs::write(&fake_exe, b"MZ-fake").expect("write exe");
    assert!(matches!(
        extract_archive(&fake_exe, &dir.join("out"), "binary"),
        Err(CoreError::Archive(_))
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn jar_archives_extract_as_zip() {
    use std::io::Write as _;
    use zip::{write::SimpleFileOptions, ZipWriter};

    let dir = std::env::temp_dir().join("boiler-extract-jar-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp");
    let archive_path = dir.join("game.jar");

    {
        let file = std::fs::File::create(&archive_path).expect("create jar");
        let mut zw = ZipWriter::new(file);
        let opts = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o644);
        zw.start_file("com/example/Main.class", opts)
            .expect("start file");
        zw.write_all(b"\xCA\xFE\xBA\xBE-class-bytes")
            .expect("write");
        zw.finish().expect("finish jar");
    }

    // Explicit "jar" hint must route to the ZIP extractor, not tar.
    let dest = dir.join("out-jar-hint");
    extract_archive(&archive_path, &dest, "jar").expect("extract with jar hint");
    assert_eq!(
        std::fs::read(dest.join("com/example/Main.class")).expect("class file"),
        b"\xCA\xFE\xBA\xBE-class-bytes"
    );

    // A mislabeled/empty hint still works via the PK magic-byte sniff.
    let dest2 = dir.join("out-auto");
    extract_archive(&archive_path, &dest2, "auto").expect("extract with auto hint");
    assert_eq!(
        std::fs::read(dest2.join("com/example/Main.class")).expect("class file"),
        b"\xCA\xFE\xBA\xBE-class-bytes"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Build a minimal `ar` archive (the `.deb` outer container) from members.
fn build_ar_archive(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"!<arch>\n");
    for (name, data) in members {
        // 60-byte POSIX ar header: name(16) mtime(12) uid(6) gid(6) mode(8) size(10) `\n`(2).
        let mut header = [b' '; 60];
        let name_field = format!("{name}/");
        header[..name_field.len()].copy_from_slice(name_field.as_bytes());
        let size_text = format!("{:<10}", data.len());
        header[48..58].copy_from_slice(size_text.as_bytes());
        header[58..].copy_from_slice(b"`\n");
        out.extend_from_slice(&header);
        out.extend_from_slice(data);
        if data.len() % 2 == 1 {
            out.push(b'\n'); // even-boundary padding
        }
    }
    out
}

/// Gzip-encode a tar containing `bin/game` (mode 0755 on unix).
fn build_data_tar_gz() -> Vec<u8> {
    let mut tar_bytes = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut tar_bytes);
        let mut header = tar::Header::new_gnu();
        header.set_path("bin/game").expect("set path");
        header.set_size(4);
        #[cfg(unix)]
        header.set_mode(0o755);
        header.set_entry_type(tar::EntryType::Regular);
        builder
            .append_data(&mut header, "bin/game", &mut std::io::Cursor::new([9u8; 4]))
            .expect("append");
        builder.finish().expect("finish tar");
    }
    let mut gz = Vec::new();
    {
        let mut enc = flate2::write::GzEncoder::new(&mut gz, flate2::Compression::default());
        std::io::Write::write_all(&mut enc, &tar_bytes).expect("gz encode");
        enc.finish().expect("finish gz");
    }
    gz
}

#[test]
fn extracts_deb_data_tar_payload() {
    let dir = std::env::temp_dir().join(format!("boiler-extract-deb-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp");

    // A realistic .deb: debian-binary + control.tar.gz (ignored) + data.tar.gz.
    let mut control_tar = Vec::new();
    tar::Builder::new(&mut control_tar)
        .finish()
        .expect("empty control tar");
    let deb_path = dir.join("game.deb");
    std::fs::write(
        &deb_path,
        build_ar_archive(&[
            ("debian-binary", b"2.0\n"),
            ("control.tar.gz", &control_tar),
            ("data.tar.gz", &build_data_tar_gz()),
        ]),
    )
    .expect("write deb");

    let dest = dir.join("out");
    extract_archive(&deb_path, &dest, "deb").expect("extract deb");
    assert_eq!(
        std::fs::read(dest.join("bin/game")).expect("game file"),
        [9u8; 4]
    );

    // The `.deb` filename suffix routes to the same extractor.
    let dest2 = dir.join("out-suffix");
    extract_archive(&deb_path, &dest2, "auto").expect("extract deb via suffix");
    assert_eq!(
        std::fs::read(dest2.join("bin/game")).expect("game file"),
        [9u8; 4]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deb_extraction_rejects_path_traversal() {
    let dir = std::env::temp_dir().join(format!("boiler-extract-deb-evil-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp");

    // A data.tar.gz whose entry escapes the staging root: the tar reader's
    // sanitize_entry_path guard must reject it exactly like every other format.
    // The `tar` crate refuses `..` names at build time, so the hostile ustar
    // header is assembled by hand (the only way a real-world evil .deb could
    // carry such an entry).
    let mut evil_tar = Vec::new();
    {
        let name = b"../evil.txt";
        let size = 5u64;
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name);
        // mode/uid/gid/mtime as 7-digit octal + NUL (8-byte fields).
        header[100..108].copy_from_slice(format!("{:07o}\0", 0o644u32).as_bytes());
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        header[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[156] = b'0'; // regular file
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        // Checksum: sum of all header bytes with the chksum field blanked.
        let mut sum = 0u32;
        for (i, b) in header.iter().enumerate() {
            if !(148..156).contains(&i) {
                sum += u32::from(*b);
            } else {
                sum += u32::from(b' ');
            }
        }
        header[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        evil_tar.extend_from_slice(&header);
        evil_tar.extend_from_slice(b"pwned");
        evil_tar.resize(1024, 0); // pad to one full data block
        evil_tar.resize(2048, 0); // two 512-byte end-of-archive blocks
    }
    let mut gz = Vec::new();
    {
        let mut enc = flate2::write::GzEncoder::new(&mut gz, flate2::Compression::default());
        std::io::Write::write_all(&mut enc, &evil_tar).expect("gz encode");
        enc.finish().expect("finish gz");
    }

    let deb_path = dir.join("evil.deb");
    std::fs::write(
        &deb_path,
        build_ar_archive(&[("debian-binary", b"2.0\n"), ("data.tar.gz", &gz)]),
    )
    .expect("write evil deb");

    let dest = dir.join("out");
    assert!(matches!(
        extract_archive(&deb_path, &dest, "deb"),
        Err(CoreError::PathTraversal(_))
    ));

    // A file that is not an ar archive fails with a typed Archive error.
    let fake = dir.join("fake.deb");
    std::fs::write(&fake, b"not an ar archive at all").expect("write fake");
    assert!(matches!(
        extract_archive(&fake, &dir.join("out2"), "deb"),
        Err(CoreError::Archive(_))
    ));

    let _ = std::fs::remove_dir_all(&dir);
}
