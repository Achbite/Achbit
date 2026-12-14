# Document design

Choose the layout for the reader, medium and requested visual direction. The supplied HTML and Typst templates illustrate one approach informed by Kami. Adapt their typography, palette and page geometry to the brief. Preserve attribution when reusing assets.

## Hierarchy and rhythm

- Choose one clear title, then headings that describe the document's real structure. Keep heading levels consecutive.
- Use reading width, contrast, spacing and alignment to make related content easy to scan. Choose emphasis according to the reading task.
- Match the requested typography to available fonts and verify coverage for the scripts in the document.
- Check paragraph rhythm, heading hierarchy and caption legibility at the intended reading size.
- Use tables for parallel information. Check long words and URLs at the narrowest supported width.
- Preserve semantic code, quotes, lists, figures and captions.

## PDF with Typst

- Use `#set page(paper: "a4", margin: 20mm)` as a starting point, adjusting page size and margins to the requested document. Add page numbering only when useful.
- Use Typst headings (`=`, `==`), lists, quotes, tables and native math so text remains selectable. Set the document language with `#set text(lang: ...)` and use fonts available to the renderer.
- Mark repeated table headers with `table.header`. Let long sections and tables flow across pages; use `#pagebreak()` only for deliberate section boundaries. Keep a short figure and caption together when needed, without putting a whole long section in an unbreakable block.
- Keep all definitions and assets in the source. Embed diagrams using `image(bytes(svg), format: "svg")` and raster graphics using image bytes. Use native Typst math for formulas.
- When using `assets/document.typ`, replace the example sections and verify the page design in the exported PDF.

## HTML

- Keep the delivered HTML self-contained: inline CSS and embedded images or SVG where appropriate. Local or remote file dependencies should be an explicit user choice, not a hidden requirement of the template.
- Set UTF-8, the document language and a meaningful HTML title. Use semantic elements so reading order survives copying.
- For browser printing, use `@page` and print styles. Keep headings with the next paragraph, and avoid splitting short figures and table rows across pages.
- Allow long sections and tables to flow. Fixed heights, absolute positioning and forcing an entire large table onto one page commonly clip content.
- Use selectable text. Render formulas and diagrams as self-contained SVG when they require more than HTML/CSS.
- Check that text and diagrams remain legible in the intended screen or print conditions, including printing with background graphics disabled.

## Content-sized effort

A short note benefits from clear typography and spacing. For longer documents, add page numbers, navigation and section summaries where they help the reader.

## Maintaining the guidance

Capture reusable layout lessons and agreed document-design choices here. When the product's design direction or template approach changes, point out the relevant Skill update and align it with the user's decision. Keep one-off measurements and review results in the task record.
