//! Paths known to both the Host and Documents. Expanding the list in the Host
//! does not include the document templates or font licenses in a core build.
macro_rules! document_guide_paths {
    ($consumer:ident) => {
        $consumer!(
            "SKILL.md",
            "references/design.md",
            "references/inline-diagrams.md",
            "references/formats.md",
            "assets/document.html",
            "assets/document.typ",
            "THIRD_PARTY_NOTICES.md",
            "licenses/typst-0.13.1-LICENSE.txt",
            "licenses/typst-assets-0.13.1-LICENSE.txt",
            "licenses/typst-assets-0.13.1-NOTICE.txt",
            "licenses/typst-assets-0.13.1-font-copyrights.txt",
            "licenses/LPPL-1.3c.txt",
        )
    };
}
pub(crate) use document_guide_paths;
