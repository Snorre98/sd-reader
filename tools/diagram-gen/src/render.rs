use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::model::{Layout, ManifestView, Node, ViewData};

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn html_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

fn colors(role: &str) -> (&'static str, &'static str) {
    match role {
        "step" => ("#EEF4FF", "#9DB8F2"),
        "decision" => ("#FFF6E0", "#E8C36A"),
        "start_end" => ("#E7F6EC", "#8BCB9F"),
        "error" => ("#FDECEC", "#EBA3A3"),
        "data" => ("#F3EEFF", "#B9A6F0"),
        "external" => ("#F2F4F7", "#B8C0CC"),
        "container" => ("#F7F8FA", "#D5DAE1"),
        _ => ("#EEF4FF", "#9DB8F2"),
    }
}

fn rich_label(node: &Node) -> String {
    let is_class = matches!(node.kind.as_str(), "concept" | "enum" | "instance");
    if is_class {
        let mut html = format!(
            "<p style=\"margin:0px;margin-top:4px;text-align:center;\"><b>{}</b></p>",
            html_escape(&node.label)
        );
        if let Some(stereotype) = &node.stereotype {
            let _ = write!(
                html,
                "<p style=\"margin:0px;text-align:center;font-style:italic;\">{}</p>",
                html_escape(stereotype)
            );
        }
        if !node.details.is_empty() {
            html.push_str("<hr size=\"1\"/>");
            html.push_str("<p style=\"margin:0px;margin-left:4px;text-align:left;\">");
            for (index, detail) in node.details.iter().enumerate() {
                if index > 0 {
                    html.push_str("<br>");
                }
                html.push_str(&html_escape(detail));
            }
            html.push_str("</p>");
        }
        return html;
    }

    let mut html = format!("<b>{}</b>", html_escape(&node.label));
    if let Some(stereotype) = &node.stereotype {
        let _ = write!(html, "<br><i>{}</i>", html_escape(stereotype));
    }
    for detail in &node.details {
        let _ = write!(html, "<br>{}", html_escape(detail));
    }
    html
}

fn node_style(node: &Node, role: &str) -> String {
    let (fill, stroke) = colors(role);
    let base = match node.kind.as_str() {
        "actor" => "shape=umlActor;verticalLabelPosition=bottom;verticalAlign=top;html=1;fontSize=12;",
        "datastore" => {
            "shape=cylinder3;whiteSpace=wrap;html=1;boundedLbl=1;backgroundOutline=1;size=15;fontSize=12;"
        }
        "component" | "generated_component" | "shared_component" => {
            "shape=component;whiteSpace=wrap;html=1;fontSize=12;"
        }
        "concept" | "enum" | "instance" => {
            "verticalAlign=top;align=left;overflow=fill;fontSize=12;fontFamily=Helvetica;html=1;whiteSpace=wrap;"
        }
        "decision" => "rhombus;perimeter=rhombusPerimeter;whiteSpace=wrap;html=1;fontSize=12;",
        "start" | "end" => "ellipse;whiteSpace=wrap;html=1;fontSize=12;",
        "skip" => "shape=process;whiteSpace=wrap;html=1;fontSize=12;",
        "external_system" => "rounded=1;whiteSpace=wrap;html=1;dashed=1;fontSize=12;",
        _ => "rounded=1;whiteSpace=wrap;html=1;fontSize=12;",
    };
    format!("{base}fillColor={fill};strokeColor={stroke};fontColor=#1B1F24;")
}

fn edge_style(kind: &str) -> Result<String, String> {
    let base = "edgeStyle=orthogonalEdgeStyle;rounded=1;html=1;strokeColor=#8A94A6;fontColor=#5A626E;defaultLabelBackgroundColor=page;";
    let specific = match kind {
        "flow" | "data" => "endArrow=classic;endFill=1;",
        "async" | "optional" => "dashed=1;endArrow=classic;endFill=1;",
        "dependency" => "dashed=1;endArrow=open;endFill=0;",
        "composition" => "startArrow=diamond;startFill=1;endArrow=none;",
        "association" => "endArrow=open;endFill=0;",
        other => return Err(format!("unsupported edge kind '{other}'")),
    };
    Ok(format!("{base}{specific}"))
}

pub fn render_view(entry: &ManifestView, view: &ViewData, layout: &Layout) -> Result<String, String> {
    let container_style = "swimlane;startSize=28;container=1;collapsible=0;horizontal=1;html=1;whiteSpace=wrap;fillColor=#F7F8FA;strokeColor=#D5DAE1;fontColor=#1B1F24;fontStyle=1;fontSize=12;";
    let node_by_id: BTreeMap<&str, &Node> = view.nodes.iter().map(|node| (node.id.as_str(), node)).collect();
    let width = layout.page.width;
    let height = layout.page.height;

    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<mxfile host=\"app.diagrams.net\" agent=\"diagram-gen\" version=\"24.0.0\">\n");
    let _ = writeln!(
        out,
        "  <diagram id=\"{}\" name=\"{}\">",
        xml_escape(&view.view_id),
        xml_escape(&view.title)
    );
    let _ = writeln!(
        out,
        "    <mxGraphModel dx=\"{width}\" dy=\"{height}\" grid=\"1\" gridSize=\"10\" guides=\"1\" tooltips=\"1\" connect=\"1\" arrows=\"1\" fold=\"1\" page=\"1\" pageScale=\"1\" pageWidth=\"{width}\" pageHeight=\"{height}\" math=\"0\" shadow=\"0\">"
    );
    out.push_str("      <root>\n");
    out.push_str("        <mxCell id=\"0\"/>\n");
    out.push_str("        <mxCell id=\"1\" parent=\"0\"/>\n");

    for container in &view.containers {
        let geometry = &layout.containers[&container.id];
        let _ = writeln!(
            out,
            "        <mxCell id=\"{}\" value=\"{}\" style=\"{}\" vertex=\"1\" parent=\"1\">",
            xml_escape(&container.id),
            xml_escape(&container.label),
            container_style
        );
        let _ = writeln!(
            out,
            "          <mxGeometry x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" as=\"geometry\"/>",
            geometry.x, geometry.y, geometry.width, geometry.height
        );
        out.push_str("        </mxCell>\n");
    }

    for node in &view.nodes {
        let geometry = &layout.vertices[&node.id];
        let parent = node.container.as_deref().unwrap_or("1");
        let label = rich_label(node);
        let style = node_style(node, &geometry.role);
        let _ = writeln!(
            out,
            "        <mxCell id=\"{}\" value=\"{}\" style=\"{}\" vertex=\"1\" parent=\"{}\">",
            xml_escape(&node.id),
            xml_escape(&label),
            style,
            xml_escape(parent)
        );
        let _ = writeln!(
            out,
            "          <mxGeometry x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" as=\"geometry\"/>",
            geometry.x, geometry.y, geometry.width, geometry.height
        );
        out.push_str("        </mxCell>\n");
    }

    for edge in &view.edges {
        let source = node_by_id
            .get(edge.source.as_str())
            .ok_or_else(|| format!("edge '{}': unknown source '{}'", edge.id, edge.source))?;
        let target = node_by_id
            .get(edge.target.as_str())
            .ok_or_else(|| format!("edge '{}': unknown target '{}'", edge.id, edge.target))?;
        let parent = match (&source.container, &target.container) {
            (Some(left), Some(right)) if left == right => left.as_str(),
            _ => "1",
        };
        let style = edge_style(&edge.kind)?;
        let _ = writeln!(
            out,
            "        <mxCell id=\"{}\" value=\"{}\" style=\"{}\" edge=\"1\" parent=\"{}\" source=\"{}\" target=\"{}\">",
            xml_escape(&edge.id),
            xml_escape(&edge.label),
            style,
            xml_escape(parent),
            xml_escape(&edge.source),
            xml_escape(&edge.target)
        );
        let waypoints = layout
            .edges
            .get(&edge.id)
            .map(|edge_layout| edge_layout.waypoints.as_slice())
            .unwrap_or(&[]);
        if waypoints.is_empty() {
            out.push_str("          <mxGeometry relative=\"1\" as=\"geometry\"/>\n");
        } else {
            out.push_str("          <mxGeometry relative=\"1\" as=\"geometry\">\n");
            out.push_str("            <Array as=\"points\">\n");
            for point in waypoints {
                let _ = writeln!(out, "              <mxPoint x=\"{}\" y=\"{}\"/>", point.x, point.y);
            }
            out.push_str("            </Array>\n");
            out.push_str("          </mxGeometry>\n");
        }
        out.push_str("        </mxCell>\n");
    }

    let header_html = format!(
        "<b>{}</b> · {} level",
        html_escape(&view.title),
        html_escape(&view.level)
    );
    let _ = writeln!(
        out,
        "        <mxCell id=\"_title\" value=\"{}\" style=\"text;html=1;align=left;verticalAlign=middle;fontSize=16;fontStyle=1;fontColor=#1B1F24;strokeColor=none;fillColor=none;\" vertex=\"1\" parent=\"1\">",
        xml_escape(&header_html)
    );
    let _ = writeln!(
        out,
        "          <mxGeometry x=\"40\" y=\"14\" width=\"{}\" height=\"28\" as=\"geometry\"/>",
        width - 80
    );
    out.push_str("        </mxCell>\n");

    let origin = entry.canonical_sources.join(", ");
    let footer = format!(
        "Generated by tools/diagram-gen from {origin}. DO NOT EDIT."
    );
    let _ = writeln!(
        out,
        "        <mxCell id=\"_provenance\" value=\"{}\" style=\"text;html=1;align=left;verticalAlign=middle;fontSize=11;fontColor=#5A626E;strokeColor=none;fillColor=none;\" vertex=\"1\" parent=\"1\">",
        xml_escape(&footer)
    );
    let _ = writeln!(
        out,
        "          <mxGeometry x=\"40\" y=\"{}\" width=\"{}\" height=\"22\" as=\"geometry\"/>",
        height - 32,
        width - 80
    );
    out.push_str("        </mxCell>\n");

    out.push_str("      </root>\n");
    out.push_str("    </mxGraphModel>\n");
    out.push_str("  </diagram>\n");
    out.push_str("</mxfile>\n");
    Ok(out)
}
