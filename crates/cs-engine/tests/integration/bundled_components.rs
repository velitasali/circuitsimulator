use std::{env, fs, process};

use cs_engine::catalog::{self, Catalog};

#[test]
fn test_zip_extraction_and_catalog_reload() {
    let tmp_dir = env::temp_dir().join(format!("cs_test_bundled_extract_{}", process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).unwrap();

    // Create a mock zip archive with a custom component XML and subcircuit
    let mut zip_data = Vec::new();
    let filename = b"MockSet/mock.xml";
    let content = br#"<itemlib><itemset name="MockSet" category="Custom">
    <item name="MockComp" type="Subcircuit" icon="mock_icon.png" />
</itemset></itemlib>"#;

    let local_header_offset = zip_data.len() as u32;
    zip_data.extend_from_slice(&[0x50, 0x4B, 0x03, 0x04]);
    zip_data.extend_from_slice(&[20, 0]);
    zip_data.extend_from_slice(&[0, 0]);
    zip_data.extend_from_slice(&[0, 0]); // Stored
    zip_data.extend_from_slice(&[0, 0, 0, 0]);
    zip_data.extend_from_slice(&[0, 0, 0, 0]);
    zip_data.extend_from_slice(&(content.len() as u32).to_le_bytes());
    zip_data.extend_from_slice(&(content.len() as u32).to_le_bytes());
    zip_data.extend_from_slice(&(filename.len() as u16).to_le_bytes());
    zip_data.extend_from_slice(&[0, 0]);
    zip_data.extend_from_slice(filename);
    zip_data.extend_from_slice(content);

    let cd_offset = zip_data.len() as u32;
    zip_data.extend_from_slice(&[0x50, 0x4B, 0x01, 0x02]);
    zip_data.extend_from_slice(&[20, 0]);
    zip_data.extend_from_slice(&[20, 0]);
    zip_data.extend_from_slice(&[0, 0]);
    zip_data.extend_from_slice(&[0, 0]);
    zip_data.extend_from_slice(&[0, 0, 0, 0]);
    zip_data.extend_from_slice(&[0, 0, 0, 0]);
    zip_data.extend_from_slice(&(content.len() as u32).to_le_bytes());
    zip_data.extend_from_slice(&(content.len() as u32).to_le_bytes());
    zip_data.extend_from_slice(&(filename.len() as u16).to_le_bytes());
    zip_data.extend_from_slice(&[0, 0]);
    zip_data.extend_from_slice(&[0, 0]);
    zip_data.extend_from_slice(&[0, 0]);
    zip_data.extend_from_slice(&[0, 0]);
    zip_data.extend_from_slice(&[0, 0, 0, 0]);
    zip_data.extend_from_slice(&local_header_offset.to_le_bytes());
    zip_data.extend_from_slice(filename);

    let cd_size = (zip_data.len() as u32) - cd_offset;

    zip_data.extend_from_slice(&[0x50, 0x4B, 0x05, 0x06]);
    zip_data.extend_from_slice(&[0, 0]);
    zip_data.extend_from_slice(&[0, 0]);
    zip_data.extend_from_slice(&[1, 0]);
    zip_data.extend_from_slice(&[1, 0]);
    zip_data.extend_from_slice(&cd_size.to_le_bytes());
    zip_data.extend_from_slice(&cd_offset.to_le_bytes());
    zip_data.extend_from_slice(&[0, 0]);

    let extracted = catalog::extract_zip(&zip_data, &tmp_dir).unwrap();
    assert_eq!(extracted.len(), 1);

    let xml_file = tmp_dir.join("MockSet/mock.xml");
    assert!(xml_file.exists());

    let mut cat = Catalog::new();
    cat.load_dir(&tmp_dir.join("MockSet"));
    assert!(cat.get("MockComp").is_some());
    let item = cat.get("MockComp").unwrap();
    assert_eq!(item.name, "MockComp");
    assert_eq!(item.typ, "Subcircuit");

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_bundled_components_first_run_seeding() {
    let tmp_dir = env::temp_dir().join(format!("cs_test_bundled_seed_{}", process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);

    assert!(!tmp_dir.join(".bundled_seeded").exists());
    catalog::ensure_bundled_components_seeded(&tmp_dir);

    assert!(tmp_dir.join(".bundled_seeded").is_file());
    for set in [
        "74", "Analog", "Arduino", "AVR", "Digipot", "MCS51", "MCS65", "PIC", "Tools", "Z80",
    ] {
        assert!(tmp_dir.join(set).is_dir(), "expected bundled set '{set}'");
    }

    let mut cat = Catalog::new();
    cat.load_dir(&tmp_dir.join("Arduino"));
    cat.load_dir(&tmp_dir.join("AVR"));
    assert!(cat.get("Uno").is_some());
    assert!(cat.get("mega328").is_some());

    // Subsequent calls respect `.bundled_seeded` and do not re-extract.
    fs::remove_dir_all(tmp_dir.join("Arduino")).unwrap();
    catalog::ensure_bundled_components_seeded(&tmp_dir);
    assert!(!tmp_dir.join("Arduino").exists());

    let _ = fs::remove_dir_all(&tmp_dir);
}
