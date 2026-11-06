//! Offline PDF export for meeting summaries and mind maps.
//!
//! Typst owns pagination and math layout. The app only converts the small
//! Markdown/tree projections already used by the meeting detail page.

use anyhow::{Result, anyhow};
use getnotic_ai::getnotic_summary::MindmapNode;
use typst_as_lib::{TypstEngine, typst_kit_options::TypstKitFontOptions};
use typst_layout::PagedDocument;

const TEMPLATE_PREFIX: &str = r#"
#set page(paper: "a4", margin: (x: 22mm, y: 20mm))
#set text(size: 10.5pt, font: "Libertinus Serif")
#set par(justify: false, leading: 0.65em)
#show heading.where(level: 1): set text(size: 20pt, weight: "bold")
#show heading.where(level: 2): set text(size: 14pt, weight: "bold")
#show heading.where(level: 3): set text(size: 11.5pt, weight: "bold")
#show math.equation: set block(spacing: 0.8em)

"#;

/// Compiles a summary Markdown projection into a PDF.
pub fn summary_pdf(title: &str, markdown: &str) -> Result<Vec<u8>> {
    let body = markdown_to_typst(markdown);
    compile_pdf(&format!(
        "{}\n= {}\n\n{}",
        TEMPLATE_PREFIX,
        typst_text(title),
        body
    ))
}

/// Compiles a mind-map tree into a PDF with nested, searchable text.
pub fn mindmap_pdf(title: &str, root: &MindmapNode) -> Result<Vec<u8>> {
    let mut body = String::new();
    body.push_str(&format!(
        "{}\n= {}\n\n#text(size: 12pt, weight: \"bold\", fill: rgb(\"#6B7280\"))[Mind Map]\n\n",
        TEMPLATE_PREFIX,
        typst_text(title)
    ));
    body.push_str(&mindmap_to_typst(root, 0, 0));
    compile_pdf(&body)
}

fn compile_pdf(source: &str) -> Result<Vec<u8>> {
    let engine = TypstEngine::builder()
        .main_file(source)
        .search_fonts_with(
            TypstKitFontOptions::default()
                .include_system_fonts(true)
                .include_embedded_fonts(true),
        )
        .build();
    let document: PagedDocument = engine
        .compile()
        .output
        .map_err(|error| anyhow!("Typst compilation failed: {error:?}"))?;
    typst_pdf::pdf(&document, &Default::default())
        .map_err(|error| anyhow!("encoding PDF failed: {error:?}"))
}

fn markdown_to_typst(markdown: &str) -> String {
    let mut out = String::new();
    let mut in_math = false;
    let mut math = String::new();
    for raw in markdown.lines() {
        let line = raw.trim_end();
        if line.trim() == "$$" {
            if in_math {
                out.push_str(&format!("$ {} $\n\n", latex_to_typst(&math)));
                math.clear();
            }
            in_math = !in_math;
            continue;
        }
        if in_math {
            math.push_str(line);
            math.push('\n');
            continue;
        }
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("### ") {
            out.push_str(&format!("=== {}\n\n", inline_to_typst(rest)));
        } else if let Some(rest) = trimmed.strip_prefix("## ") {
            out.push_str(&format!("== {}\n\n", inline_to_typst(rest)));
        } else if let Some(rest) = trimmed.strip_prefix("# ") {
            out.push_str(&format!("= {}\n\n", inline_to_typst(rest)));
        } else if let Some(rest) = trimmed.strip_prefix("- ") {
            out.push_str(&format!("- {}\n", inline_to_typst(rest)));
        } else if trimmed.is_empty() {
            out.push('\n');
        } else {
            out.push_str(&inline_to_typst(trimmed));
            out.push_str("\n\n");
        }
    }
    if in_math && !math.trim().is_empty() {
        out.push_str(&format!("$ {} $\n", latex_to_typst(&math)));
    }
    out
}

fn mindmap_to_typst(node: &MindmapNode, depth: usize, branch: usize) -> String {
    let mut out = String::new();
    let (fill, size) = match depth {
        0 => ("#FFF1E6", 15),
        1 => (["#EAF3FF", "#EAF8EF", "#F4EEFF"][branch % 3], 12),
        _ => ("#F3F4F6", 10),
    };
    if !node.text.trim().is_empty() {
        out.push_str(&format!(
            "#pad(left: {}pt)[#block(width: 100%, fill: rgb(\"{}\"), inset: 9pt, radius: 4pt)[#text(size: {}pt, weight: \"bold\")[{}]]]\n#v(5pt)\n",
            depth * 16,
            fill,
            size,
            inline_to_typst(&node.text),
        ));
    }
    for (index, child) in node.children.iter().enumerate() {
        out.push_str(&mindmap_to_typst(
            child,
            depth + 1,
            if depth == 0 { index } else { branch },
        ));
    }
    out
}

fn inline_to_typst(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('$') {
        out.push_str(&typst_text(&rest[..start]));
        let Some(end) = rest[start + 1..].find('$') else {
            out.push_str(&typst_text(&rest[start..]));
            return out;
        };
        let end = start + end + 1;
        out.push_str(&format!("$ {} $", latex_to_typst(&rest[start + 1..end])));
        rest = &rest[end + 1..];
    }
    out.push_str(&typst_text(rest));
    out
}

fn typst_text(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('#', "\\#")
        .replace('$', "\\$")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

/// Small, deliberately conservative LaTeX-to-Typst conversion for model output.
fn latex_to_typst(input: &str) -> String {
    let mut value = input.trim().replace("\\left", "").replace("\\right", "");
    for (from, to) in [
        ("\\frac", "frac"),
        ("\\sqrt", "sqrt"),
        ("\\sum", "sum"),
        ("\\int", "integral"),
        ("\\times", "times"),
        ("\\cdot", "dot"),
        ("\\leq", "<="),
        ("\\geq", ">="),
        ("\\neq", "!="),
        ("\\alpha", "alpha"),
        ("\\beta", "beta"),
        ("\\gamma", "gamma"),
        ("\\Delta", "Delta"),
        ("\\pi", "pi"),
    ] {
        value = value.replace(from, to);
    }
    value = value
        .replace("\\mathbf", "bold")
        .replace("\\text", "upright")
        .replace('{', "(")
        .replace('}', ")")
        // Typst's `frac` takes comma-separated arguments; this covers the
        // common flat LaTeX form `\\frac{a}{b}` after brace conversion.
        .replace(")(", ", ")
        .replace('^', "^")
        .replace('_', "_");
    split_math_variables(&value)
}

fn split_math_variables(value: &str) -> String {
    const WORDS: &[&str] = &[
        "alpha", "beta", "gamma", "Delta", "pi", "frac", "sqrt", "sum", "integral", "times", "dot",
        "bold", "upright",
    ];
    let mut out = String::new();
    let mut run = String::new();
    let flush = |out: &mut String, run: &mut String| {
        if run.len() > 1 && run.len() <= 3 && !WORDS.contains(&run.as_str()) {
            for (ix, ch) in run.chars().enumerate() {
                if ix > 0 {
                    out.push(' ');
                }
                out.push(ch);
            }
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for ch in value.chars() {
        if ch.is_ascii_alphabetic() {
            run.push(ch);
        } else {
            flush(&mut out, &mut run);
            out.push(ch);
        }
    }
    flush(&mut out, &mut run);
    out
}

#[cfg(test)]
mod tests {
    use super::{latex_to_typst, markdown_to_typst, mindmap_pdf, mindmap_to_typst, summary_pdf};
    use getnotic_ai::getnotic_summary::MindmapNode;

    #[test]
    fn converts_common_math_without_dropping_text() {
        let output = markdown_to_typst("## Result\n\nEnergy $E=mc^2$.\n\n$$\n\\frac{a}{b}\n$$");
        assert!(output.contains("== Result"));
        assert!(output.contains("$ E=m c^2 $"));
        assert!(output.contains("frac(a, b)"));
    }

    #[test]
    fn maps_latex_symbols() {
        assert_eq!(latex_to_typst(r"\alpha \leq \beta"), "alpha <= beta");
    }

    #[test]
    fn compiles_a_formula_pdf() {
        let pdf = summary_pdf("Formula", "Energy $E=mc^2$.").expect("formula PDF");
        assert!(pdf.starts_with(b"%PDF-"));
    }

    #[test]
    fn mindmap_pdf_uses_the_tree_nodes_and_card_layout() {
        let root = MindmapNode {
            text: "Meeting plan".into(),
            children: vec![MindmapNode {
                text: "Timeline".into(),
                children: vec![MindmapNode {
                    text: "Launch Friday".into(),
                    children: Vec::new(),
                }],
            }],
        };
        let source = mindmap_to_typst(&root, 0, 0);
        assert!(source.contains("Meeting plan"));
        assert!(source.contains("Timeline"));
        assert!(source.contains("Launch Friday"));
        assert!(source.contains("#block(width: 100%"));
        assert!(
            mindmap_pdf("Meeting", &root)
                .expect("mind map PDF")
                .starts_with(b"%PDF-")
        );
    }
}
