//! Generate typed identities at build time. The marketplace can distribute code
//! for a reviewed contract but cannot introduce a new effect, entry point or URI.
use serde_json::Value;
use std::{collections::BTreeSet, env, fs, path::PathBuf};

fn main() {
    const CONTRACT: &str = "../../userspace/session-core/src/local-agent/pluginCapabilities.json";
    println!("cargo:rerun-if-changed={CONTRACT}");
    let declarations: Vec<Value> =
        serde_json::from_slice(&fs::read(CONTRACT).unwrap()).expect("trusted plugin declarations");
    let mut identities = BTreeSet::new();
    let mut variants = Vec::new();
    let mut descriptors = Vec::new();
    for row in &declarations {
        let get = |key: &str| {
            row[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| panic!("missing native {key}"))
        };
        let slug = get("slug");
        assert!(slug.bytes().all(|c| c.is_ascii_lowercase()));
        assert_eq!(get("id"), format!("achbit-{slug}"));
        assert_eq!(get("registrationId"), format!("native:achbit-{slug}"));
        assert!(matches!(
            get("effect"),
            "workspaceRead" | "workspaceWrite" | "networkRead" | "external"
        ));
        assert!(
            matches!(get("uri").split_once('@'), Some((id, "builtin"|"first-party")) if id == format!("plugin://{slug}"))
        );
        assert!(
            get("entry").starts_with("achbit-")
                && get("entry")
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c == b'-')
        );
        assert!(
            get("storage") == "plugins/managed"
                || get("storage") == format!("plugins/managed-{slug}")
        );
        for field in [
            "slug",
            "id",
            "registrationId",
            "uri",
            "entry",
            "runtime",
            "storage",
        ] {
            assert!(identities.insert((field, get(field))), "duplicate {field}");
        }
        let mut variant = slug.to_owned();
        variant[..1].make_ascii_uppercase();
        variants.push(variant);
        let mut fields = Vec::new();
        for key in [
            "slug",
            "id",
            "registrationId",
            "uri",
            "name",
            "entry",
            "effect",
            "runtime",
            "storage",
        ] {
            let field = if key == "registrationId" {
                "registration_id"
            } else {
                key
            };
            fields.push(format!("{field}: {:?}", get(key)));
        }
        fields.push(format!(
            "bundled: bundled(option_env!(\"ACHBIT_BUNDLED_{}\"))",
            slug.to_ascii_uppercase()
        ));
        descriptors.push(format!("NativeDescriptor {{ {} }}", fields.join(",")));
    }
    let n = variants.len();
    let code = format!(
        "#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
        pub enum NativePlugin {{ {} }}
        impl NativePlugin {{
            pub const ALL: [Self; {n}] = [Self::{}];
            pub fn descriptor(self) -> &'static NativeDescriptor {{
                static ALL: [NativeDescriptor; {n}] = [{}];
                &ALL[self as usize]
            }}
        }}",
        variants.join(","),
        variants.join(", Self::"),
        descriptors.join(",")
    );
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("native_plugins.rs"),
        code,
    )
    .unwrap();
}
