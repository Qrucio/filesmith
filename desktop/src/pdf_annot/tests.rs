use super::*;
use crate::pdf_text::PdfRect;
use lopdf::{Document, Object, dictionary};
use std::collections::{BTreeMap, HashSet};
use std::time::Instant;

fn make_test_pdf(page_specs: &[([i64; 4], Option<[i64; 4]>, i64)]) -> (tempfile::TempDir, std::path::PathBuf) {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let mut kids = Vec::new();
    for &(media, crop, rotate) in page_specs {
        let mut dict = dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![media[0].into(), media[1].into(), media[2].into(), media[3].into()],
        };
        if let Some(c) = crop {
            dict.set(
                "CropBox",
                vec![c[0].into(), c[1].into(), c[2].into(), c[3].into()],
            );
        }
        if rotate != 0 {
            dict.set("Rotate", rotate);
        }
        let pid = doc.add_object(dict);
        kids.push(Object::Reference(pid));
    }
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => page_specs.len() as i64,
        }
        .into(),
    );
    let root = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", root);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.pdf");
    doc.save(&path).unwrap();
    (dir, path)
}

#[test]
fn display_rotation_transforms_are_exact_roundtrips() {
    let pts = [
        NormPoint::new(0.0, 0.0),
        NormPoint::new(1.0, 0.0),
        NormPoint::new(0.23, 0.71),
        NormPoint::new(0.85, 0.12),
        NormPoint::new(0.5, 0.5),
    ];
    for rot in 0..4u8 {
        for &p in &pts {
            let disp = norm_to_display(p, rot);
            let back = display_to_norm(disp, rot);
            assert!(
                (back.x - p.x).abs() < 1e-6 && (back.y - p.y).abs() < 1e-6,
                "rot={rot} p={p:?} disp={disp:?} back={back:?}"
            );
        }
    }
    // 4 consecutive 90° CW rotations return to identity.
    let p = NormPoint::new(0.17, 0.63);
    let r4 = (0..4).fold(p, |acc, _| norm_to_display(acc, 1));
    assert!((r4.x - p.x).abs() < 1e-6 && (r4.y - p.y).abs() < 1e-6);
}

#[test]
fn pdf_page_box_transforms_handle_all_rotations_and_nonzero_cropbox() {
    let boxes = [
        PageBox::new(0.0, 0.0, 612.0, 792.0, 0),
        PageBox::new(0.0, 0.0, 612.0, 792.0, 90),
        PageBox::new(0.0, 0.0, 612.0, 792.0, 180),
        PageBox::new(0.0, 0.0, 612.0, 792.0, 270),
        PageBox::new(18.0, 36.0, 594.0, 756.0, 0),
        PageBox::new(18.0, 36.0, 594.0, 756.0, 90),
        PageBox::new(18.0, 36.0, 594.0, 756.0, 180),
        PageBox::new(18.0, 36.0, 594.0, 756.0, 270),
    ];
    let sample = NormPoint::new(0.22, 0.78);
    let rect = PdfRect::clamped(0.12, 0.31, 0.68, 0.44);
    for pbox in boxes {
        let user = pbox.norm_to_pdf(sample);
        let back = pbox.pdf_to_norm(user[0], user[1]);
        assert!(
            (back.x - sample.x).abs() < 1e-5 && (back.y - sample.y).abs() < 1e-5,
            "pbox={pbox:?} user={user:?} back={back:?}"
        );
        let quad = pbox.rect_to_pdf_quad(rect);
        let qback = pbox.pdf_quad_to_rect(&quad).unwrap();
        assert!((qback.x - rect.x).abs() < 1e-5, "pbox={pbox:?}");
        assert!((qback.y - rect.y).abs() < 1e-5, "pbox={pbox:?}");
        assert!((qback.w - rect.w).abs() < 1e-5, "pbox={pbox:?}");
        assert!((qback.h - rect.h).abs() < 1e-5, "pbox={pbox:?}");
    }
    // Check explicit top-left anchor for unrotated Letter page.
    let letter = PageBox::new(0.0, 0.0, 612.0, 792.0, 0);
    assert_eq!(letter.norm_to_pdf(NormPoint::new(0.0, 0.0)), [0.0, 792.0]);
    assert_eq!(letter.norm_to_pdf(NormPoint::new(1.0, 1.0)), [612.0, 0.0]);
    // 90° CW: viewed top-left maps to user bottom-left (0, 0).
    let rot90 = PageBox::new(0.0, 0.0, 612.0, 792.0, 90);
    assert_eq!(rot90.norm_to_pdf(NormPoint::new(0.0, 0.0)), [0.0, 0.0]);
    assert_eq!(rot90.upright_size(), (792.0, 612.0));
}

#[test]
fn rdp_simplification_collapses_collinear_preserves_corners_and_handles_huge_strokes() {
    // Collinear line collapses to 2 endpoints.
    let line: Vec<NormPoint> = (0..100)
        .map(|i| NormPoint::new(i as f32 / 99.0, i as f32 / 99.0))
        .collect();
    let simple = simplify_rdp(&line, RDP_EPSILON_NORM);
    assert_eq!(simple.len(), 2);
    assert_eq!(simple[0], line[0]);
    assert_eq!(simple[1], line[99]);

    // Sharp L-corner stays intact.
    let l_shape = vec![
        NormPoint::new(0.1, 0.1),
        NormPoint::new(0.1, 0.3),
        NormPoint::new(0.1, 0.5),
        NormPoint::new(0.3, 0.5),
        NormPoint::new(0.5, 0.5),
    ];
    let simple_l = simplify_rdp(&l_shape, RDP_EPSILON_NORM);
    assert_eq!(simple_l.len(), 3);
    assert_eq!(simple_l[1], NormPoint::new(0.1, 0.5));

    // Iterative algorithm handles 50,000 points without stack overflow.
    let huge: Vec<NormPoint> = (0..50_000)
        .map(|i| {
            let t = i as f32 / 49_999.0;
            NormPoint::new(t, 0.5 + 0.0001 * (t * 200.0).sin())
        })
        .collect();
    let decimated = simplify_rdp(&huge, RDP_EPSILON_NORM);
    assert!(decimated.len() < 50, "expected heavy decimation, got {}", decimated.len());
}

#[test]
fn merge_line_rects_and_subword_selection_rect() {
    let rects = [
        PdfRect::clamped(0.10, 0.20, 0.25, 0.22),
        PdfRect::clamped(0.252, 0.20, 0.40, 0.22),
        PdfRect::clamped(0.10, 0.25, 0.35, 0.27),
    ];
    let merged = merge_line_rects(&rects);
    assert_eq!(merged.len(), 2);
    assert!((merged[0].x - 0.10).abs() < 1e-5 && (merged[0].w - 0.30).abs() < 1e-5);
    assert!((merged[1].y - 0.25).abs() < 1e-5);

    let pages = crate::pdf_text::parse_bbox_xml(
        br#"<page width="100" height="200"><line xMin="10" xMax="90" yMin="20" yMax="30"><word xMin="10" xMax="50">abcdefgh</word><word xMin="60" xMax="90">ijklmn</word></line></page>"#,
    );
    let run = &pages[0][0];
    let half = run.selection_rect(0, 4).unwrap();
    assert!((half.x - 0.10).abs() < 1e-4);
    assert!((half.w - 0.20).abs() < 0.02, "got w={}", half.w);
}

#[test]
fn hit_testing_uses_bbox_rejection_z_order_and_isotropic_tolerance() {
    let mut ann = PdfAnnotState::new();
    let page_pt = (612.0, 792.0);
    let id1 = ann.add_annotation(
        0,
        HIGHLIGHT_COLORS[0].1,
        HIGHLIGHT_OPACITY,
        AnnotKind::Markup {
            kind: MarkupKind::Highlight,
            rects: Box::new([PdfRect::clamped(0.2, 0.2, 0.5, 0.25)]),
        },
        page_pt,
    );
    let id2 = ann.add_annotation(
        0,
        PEN_COLORS[1].1,
        1.0,
        AnnotKind::Ink {
            highlighter: false,
            width_pt: 4.0,
            strokes: Box::new([Box::new([
                NormPoint::new(0.2, 0.22),
                NormPoint::new(0.5, 0.22),
            ])]),
        },
        page_pt,
    );
    let id3 = ann.add_annotation(
        0,
        PEN_COLORS[2].1,
        1.0,
        AnnotKind::Ink {
            highlighter: false,
            width_pt: 3.0,
            strokes: Box::new([Box::new([NormPoint::new(0.8, 0.8)])]),
        },
        page_pt,
    );
    let list = ann.page_annots(0);
    // Topmost hit wins where highlight and ink overlap.
    assert_eq!(list[pick_annotation(list, NormPoint::new(0.35, 0.22), 5.0, page_pt).unwrap()].id, id2);
    // Highlight still hits slightly away from the ink centerline.
    assert_eq!(list[pick_annotation(list, NormPoint::new(0.35, 0.245), 2.0, page_pt).unwrap()].id, id1);
    // Single-point dot stroke hits within tolerance.
    assert_eq!(list[pick_annotation(list, NormPoint::new(0.805, 0.802), 6.0, page_pt).unwrap()].id, id3);
    // Empty space misses.
    assert!(pick_annotation(list, NormPoint::new(0.05, 0.9), 5.0, page_pt).is_none());
}

#[test]
fn undo_redo_supports_batch_erase_updates_and_history_cap() {
    let mut ann = PdfAnnotState::new();
    let pt = (612.0, 792.0);
    let a = ann.add_annotation(
        0,
        PEN_COLORS[0].1,
        1.0,
        AnnotKind::Ink {
            highlighter: false,
            width_pt: 2.0,
            strokes: Box::new([Box::new([NormPoint::new(0.1, 0.1), NormPoint::new(0.2, 0.2)])]),
        },
        pt,
    );
    let b = ann.add_annotation(
        0,
        HIGHLIGHT_COLORS[0].1,
        HIGHLIGHT_OPACITY,
        AnnotKind::Markup {
            kind: MarkupKind::Highlight,
            rects: Box::new([PdfRect::clamped(0.3, 0.3, 0.5, 0.33)]),
        },
        pt,
    );
    assert_eq!(ann.total_count(), 2);

    // Recolor + change markup kind.
    assert!(ann.update_annotation(0, b, HIGHLIGHT_COLORS[2].1, Some(MarkupKind::Underline)));
    assert_eq!(ann.page_annots(0)[1].color, HIGHLIGHT_COLORS[2].1);
    assert!(matches!(
        ann.page_annots(0)[1].kind,
        AnnotKind::Markup { kind: MarkupKind::Underline, .. }
    ));

    // Grouped batch erase undoes as ONE action.
    ann.remove_by_id(0, a, true);
    ann.remove_by_id(0, b, true);
    ann.commit_erase_batch();
    assert_eq!(ann.total_count(), 0);
    assert!(ann.undo());
    assert_eq!(ann.total_count(), 2);
    assert!(ann.redo());
    assert_eq!(ann.total_count(), 0);
    assert!(ann.undo());
    assert!(ann.undo()); // reverts recolor + underline
    assert_eq!(ann.page_annots(0)[1].color, HIGHLIGHT_COLORS[0].1);

    // Undo cap is respected.
    for i in 0..(MAX_UNDO_STEPS + 50) {
        let x = (i % 10) as f32 * 0.08 + 0.05;
        ann.add_annotation(
            0,
            PEN_COLORS[0].1,
            1.0,
            AnnotKind::Ink {
                highlighter: false,
                width_pt: 2.0,
                strokes: Box::new([Box::new([NormPoint::new(x, 0.5)])]),
            },
            pt,
        );
    }
    assert_eq!(ann.undo.len(), MAX_UNDO_STEPS);
}

#[test]
fn pdf_round_trip_preserves_foreign_annots_rotations_cropbox_and_ap_streams() {
    let (_dir, path) = make_test_pdf(&[
        ([0, 0, 612, 792], None, 0),
        ([0, 0, 612, 792], None, 90),
        ([0, 0, 612, 792], Some([18, 36, 594, 756]), 180),
        ([0, 0, 612, 792], None, 270),
    ]);
    // Insert a foreign /Link annotation on page 1 that must survive untouched.
    {
        let mut doc = Document::load(&path).unwrap();
        let page1 = doc.get_pages()[&1];
        let link = doc.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Link",
            "Rect" => vec![10.into(), 10.into(), 100.into(), 30.into()],
            "Border" => vec![0.into(), 0.into(), 0.into()],
        });
        doc.get_dictionary_mut(page1)
            .unwrap()
            .set("Annots", vec![Object::Reference(link)]);
        doc.save(&path).unwrap();
    }

    let mut ann = PdfAnnotState::new();
    let hl_id = ann.add_annotation(
        0,
        HIGHLIGHT_COLORS[0].1,
        HIGHLIGHT_OPACITY,
        AnnotKind::Markup {
            kind: MarkupKind::Highlight,
            rects: Box::new([PdfRect::clamped(0.1, 0.2, 0.6, 0.23)]),
        },
        (612.0, 792.0),
    );
    let _ul_id = ann.add_annotation(
        1,
        PEN_COLORS[2].1,
        1.0,
        AnnotKind::Markup {
            kind: MarkupKind::Underline,
            rects: Box::new([PdfRect::clamped(0.15, 0.4, 0.55, 0.43)]),
        },
        (792.0, 612.0),
    );
    let _so_id = ann.add_annotation(
        2,
        PEN_COLORS[4].1,
        1.0,
        AnnotKind::Markup {
            kind: MarkupKind::StrikeOut,
            rects: Box::new([PdfRect::clamped(0.2, 0.3, 0.7, 0.34)]),
        },
        (576.0, 720.0),
    );
    let _ink_id = ann.add_annotation(
        3,
        PEN_COLORS[1].1,
        1.0,
        AnnotKind::Ink {
            highlighter: false,
            width_pt: 3.5,
            strokes: Box::new([Box::new([
                NormPoint::new(0.1, 0.1),
                NormPoint::new(0.4, 0.3),
                NormPoint::new(0.8, 0.2),
            ])]),
        },
        (792.0, 612.0),
    );
    let _hlink_id = ann.add_annotation(
        0,
        HIGHLIGHT_COLORS[1].1,
        HIGHLIGHT_INK_OPACITY,
        AnnotKind::Ink {
            highlighter: true,
            width_pt: 18.0,
            strokes: Box::new([Box::new([
                NormPoint::new(0.2, 0.5),
                NormPoint::new(0.7, 0.5),
            ])]),
        },
        (612.0, 792.0),
    );

    let written = pdf_io::save_pdf_with_annotations(&path, &path, &ann.pages, &ann.deleted_source_objs).unwrap();
    assert_eq!(written.len(), 5);
    ann.mark_saved(&written);
    assert!(!ann.dirty);

    // Inspect raw PDF dictionaries for /AP /N, Multiply ExtGState, /Link survival.
    let saved_doc = Document::load(&path).unwrap();
    let page1 = saved_doc.get_pages()[&1];
    let annots_arr = saved_doc
        .get_dictionary(page1)
        .unwrap()
        .get(b"Annots")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(annots_arr.len(), 3); // foreign Link + Highlight + highlighter Ink
    let mut saw_link = false;
    let mut saw_multiply = false;
    for obj in annots_arr {
        let oid = obj.as_reference().unwrap();
        let d = saved_doc.get_dictionary(oid).unwrap();
        let sub = d.get(b"Subtype").unwrap().as_name().unwrap();
        if sub == b"Link" {
            saw_link = true;
            continue;
        }
        let ap_id = d
            .get(b"AP")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"N")
            .unwrap()
            .as_reference()
            .unwrap();
        let stream = saved_doc.get_object(ap_id).unwrap().as_stream().unwrap();
        let res = stream.dict.get(b"Resources").unwrap().as_dict().unwrap();
        let gs = res
            .get(b"ExtGState")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"G0")
            .unwrap()
            .as_dict()
            .unwrap();
        if gs.get(b"BM").and_then(Object::as_name).ok() == Some(b"Multiply") {
            saw_multiply = true;
        }
    }
    assert!(saw_link, "foreign Link annotation must be preserved");
    assert!(saw_multiply, "highlight appearance stream must use Multiply blend mode");

    // Reload and verify geometry across all 4 rotated / cropped pages.
    let reloaded = pdf_io::load_annotations(&path).unwrap();
    assert_eq!(reloaded[&0].len(), 2);
    assert_eq!(reloaded[&1].len(), 1);
    assert_eq!(reloaded[&2].len(), 1);
    assert_eq!(reloaded[&3].len(), 1);
    if let AnnotKind::Markup { kind, rects } = &reloaded[&0][0].kind {
        assert_eq!(*kind, MarkupKind::Highlight);
        assert!((rects[0].x - 0.1).abs() < 0.005);
        assert!((rects[0].y - 0.2).abs() < 0.005);
        assert!((rects[0].w - 0.5).abs() < 0.005);
    } else {
        panic!("expected Highlight on page 0");
    }
    if let AnnotKind::Ink { highlighter, width_pt, strokes } = &reloaded[&3][0].kind {
        assert!(!highlighter);
        assert!((*width_pt - 3.5).abs() < 0.05);
        assert_eq!(strokes[0].len(), 3);
        assert!((strokes[0][1].x - 0.4).abs() < 0.005);
        assert!((strokes[0][1].y - 0.3).abs() < 0.005);
    } else {
        panic!("expected pen Ink on rotated page 3");
    }

    // Delete the loaded highlight and recolor? Test re-save removes deleted object cleanly.
    let mut ann2 = PdfAnnotState::new();
    ann2.set_loaded(reloaded);
    let hl_loaded_id = ann2.page_annots(0)[0].id;
    let deleted_oid = ann2.page_annots(0)[0].source_obj.unwrap();
    assert!(ann2.remove_by_id(0, hl_loaded_id, false).is_some());
    assert!(ann2.deleted_source_objs.contains(&deleted_oid));

    // Also verify write_clean_base_copy removes the deleted object while keeping /Link.
    let clean_path = _dir.path().join("clean.pdf");
    pdf_io::write_clean_base_copy(&path, &clean_path, &ann2.deleted_source_objs).unwrap();
    let clean_loaded = pdf_io::load_annotations(&clean_path).unwrap();
    assert_eq!(clean_loaded[&0].len(), 1); // only highlighter Ink left on page 0

    let _ = hl_id;
    let written2 = pdf_io::save_pdf_with_annotations(&path, &path, &ann2.pages, &ann2.deleted_source_objs).unwrap();
    assert!(written2.is_empty());
    let final_loaded = pdf_io::load_annotations(&path).unwrap();
    assert_eq!(final_loaded[&0].len(), 1);
    assert_eq!(final_loaded[&1].len(), 1);
    assert_eq!(final_loaded[&2].len(), 1);
    assert_eq!(final_loaded[&3].len(), 1);
}

#[test]
fn real_sample_pdf_save_and_reload_round_trip() {
    let sample = crate::engine::resolve_sample("scan-pack.pdf").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("annotated-sample.pdf");
    let mut ann = PdfAnnotState::new();
    ann.add_annotation(
        0,
        HIGHLIGHT_COLORS[0].1,
        HIGHLIGHT_OPACITY,
        AnnotKind::Markup {
            kind: MarkupKind::Highlight,
            rects: Box::new([PdfRect::clamped(0.1, 0.1, 0.5, 0.14)]),
        },
        (612.0, 792.0),
    );
    pdf_io::save_pdf_with_annotations(&sample, &out, &ann.pages, &ann.deleted_source_objs).unwrap();
    let loaded = pdf_io::load_annotations(&out).unwrap();
    assert_eq!(loaded[&0].len(), 1);
}

#[test]
fn rasterizer_separates_multiply_and_normal_layers_and_avoids_highlighter_beading() {
    let mut ann = PdfAnnotState::new();
    let page_pt = (612.0, 792.0);
    // Empty page returns (None, None) -> zero texture allocation.
    assert_eq!(
        raster::raster_page_overlays(&[], (200, 260), 0, page_pt, None),
        (None, None)
    );
    ann.add_annotation(
        0,
        HIGHLIGHT_COLORS[0].1,
        HIGHLIGHT_OPACITY,
        AnnotKind::Markup {
            kind: MarkupKind::Highlight,
            rects: Box::new([PdfRect::clamped(0.2, 0.2, 0.6, 0.3)]),
        },
        page_pt,
    );
    let (mul, norm) = raster::raster_page_overlays(ann.page_annots(0), (200, 260), 0, page_pt, None);
    assert!(mul.is_some());
    assert!(norm.is_none());

    // Live highlighter stroke crossing itself must NOT double-darken overlap alpha!
    let mut live = LiveStroke::begin(
        0,
        0,
        true,
        HIGHLIGHT_COLORS[0].1,
        HIGHLIGHT_INK_OPACITY,
        24.0,
        page_pt,
        (200, 260),
        NormPoint::new(0.2, 0.5),
    );
    assert!(live.push_point(NormPoint::new(0.8, 0.5)));
    assert!(live.push_point(NormPoint::new(0.2, 0.5))); // retrace straight back over itself
    let expected_alpha = (HIGHLIGHT_INK_OPACITY * 255.0).round() as u8;
    let center_idx = (130 * 200 + 100) * 4 + 3;
    assert_eq!(
        live.rgba[center_idx], expected_alpha,
        "self-overlapping highlighter stroke must have uniform max-coverage alpha"
    );
    // Distance filter ignores micro jitter.
    assert!(!live.push_point(NormPoint::new(0.2001, 0.5001)));
}

#[test]
fn stress_many_annotations_stay_fast_compact_and_cache_bounded() {
    let page_pt = (612.0, 792.0);
    let mut ann = PdfAnnotState::new();
    let total_pages = 100usize;
    let mut raw_points = 0usize;
    let mut kept_points = 0usize;

    // 2,000 ink strokes + 500 highlights across 100 pages.
    for i in 0..2000usize {
        let slot = i % total_pages;
        let base_y = ((i / total_pages) % 20) as f32 * 0.04 + 0.05;
        let raw: Vec<NormPoint> = (0..40)
            .map(|k| {
                let t = k as f32 / 39.0;
                NormPoint::new(0.1 + t * 0.7, base_y + (t * 6.0).sin() * 0.01)
            })
            .collect();
        raw_points += raw.len();
        let simple = simplify_rdp(&raw, RDP_EPSILON_NORM);
        kept_points += simple.len();
        ann.add_annotation(
            slot,
            PEN_COLORS[i % PEN_COLORS.len()].1,
            if i % 4 == 0 { HIGHLIGHT_INK_OPACITY } else { 1.0 },
            AnnotKind::Ink {
                highlighter: i % 4 == 0,
                width_pt: if i % 4 == 0 { 16.0 } else { 2.5 },
                strokes: Box::new([simple]),
            },
            page_pt,
        );
    }
    for i in 0..500usize {
        let slot = i % total_pages;
        let y = ((i / total_pages) % 5) as f32 * 0.12 + 0.08;
        ann.add_annotation(
            slot,
            HIGHLIGHT_COLORS[i % HIGHLIGHT_COLORS.len()].1,
            HIGHLIGHT_OPACITY,
            AnnotKind::Markup {
                kind: MarkupKind::Highlight,
                rects: Box::new([PdfRect::clamped(0.1, y, 0.8, y + 0.02)]),
            },
            page_pt,
        );
    }
    assert_eq!(ann.total_count(), 2500);
    assert!(
        kept_points * 2 < raw_points,
        "expected >50% RDP reduction, got {kept_points}/{raw_points}"
    );

    // 1,000 hit-test queries must be blazingly fast.
    let t0 = Instant::now();
    for q in 0..1000usize {
        let slot = q % total_pages;
        let list = ann.page_annots(slot);
        let p = NormPoint::new(((q * 37) % 100) as f32 / 100.0, ((q * 73) % 100) as f32 / 100.0);
        let _ = pick_annotation(list, p, 8.0, page_pt);
    }
    assert!(
        t0.elapsed().as_millis() < 250,
        "hit-testing 1000 queries took too long: {:?}",
        t0.elapsed()
    );

    // LRU overlay cache must never exceed MAX_OVERLAY_CACHE_PAGES even when scrolling 50 pages.
    let mut cache = ui::OverlayCache::default();
    for slot in 0..50 {
        let _ = cache.ensure(&ann, slot, 0, 400.0, 520.0, 1.0, page_pt);
    }
    let mut hits = 0usize;
    for slot in (50 - MAX_OVERLAY_CACHE_PAGES)..50 {
        if cache.ensure(&ann, slot, 0, 400.0, 520.0, 1.0, page_pt).0.is_some() {
            hits += 1;
        }
    }
    assert_eq!(hits, MAX_OVERLAY_CACHE_PAGES);
    assert_eq!(
        ann.ensure_overlay(0, 0, 400.0, 520.0, 1.0, page_pt).0.is_some(),
        true
    );

    // Verify full PDF serialization & reload for a 10-page slice with 250 annotations.
    let specs: Vec<_> = (0..10).map(|_| ([0, 0, 612, 792], None, 0)).collect();
    let (_dir, path) = make_test_pdf(&specs);
    let slice: BTreeMap<_, _> = ann
        .pages
        .iter()
        .filter(|&(&k, _)| k < 10)
        .map(|(&k, v)| (k, v.clone()))
        .collect();
    let expected: usize = slice.values().map(Vec::len).sum();
    pdf_io::save_pdf_with_annotations(&path, &path, &slice, &HashSet::new()).unwrap();
    let reloaded = pdf_io::load_annotations(&path).unwrap();
    let got: usize = reloaded.values().map(Vec::len).sum();
    assert_eq!(got, expected);
}

#[test]
fn close_guard_treats_annotated_pdf_as_dirty_and_saves() {
    use crate::{State, close_guard, engine::Kind};
    let (_dir, path) = make_test_pdf(&[([0, 0, 612, 792], None, 0)]);
    let mut s = State::empty();
    let mut d = State::make_doc(1, Some(path.clone()), "doc".into(), Kind::Pdf);
    d.loading = false;
    let mut ann = PdfAnnotState::new();
    ann.add_annotation(
        0,
        HIGHLIGHT_COLORS[0].1,
        HIGHLIGHT_OPACITY,
        AnnotKind::Markup {
            kind: MarkupKind::Highlight,
            rects: Box::new([PdfRect::clamped(0.1, 0.2, 0.4, 0.23)]),
        },
        (612.0, 792.0),
    );
    d.pdf_annots = Some(ann);
    s.docs.push(d);
    s.active = Some(0);

    assert!(s.docs[0].dirty());
    assert!(close_guard::defer(&mut s, close_guard::Request::One(1)));
    assert!(s.pending_close.is_some());

    // Saving via pdf_annot::ui::save_pdf_to_path clears dirty and writes to disk.
    ui::save_pdf_to_path(&mut s, 1, path.clone(), false).unwrap();
    assert!(!s.docs[0].dirty());
    let reloaded = pdf_io::load_annotations(&path).unwrap();
    assert_eq!(reloaded[&0].len(), 1);
}

#[test]
fn floating_toolbar_dock_centers_snapping_hysteresis_and_flick() {
    let (sw, sh) = (1200.0, 800.0);
    // Horizontal vs vertical dimensions swap cleanly.
    let h_sz = ui::bar_size(DockEdge::Top, AnnotTool::Highlighter);
    let v_sz = ui::bar_size(DockEdge::Left, AnnotTool::Highlighter);
    assert_eq!(h_sz[1], ui::BAR_THICKNESS);
    assert_eq!(v_sz[0], ui::BAR_THICKNESS);
    assert_eq!(h_sz[0], v_sz[1]);

    // Default is top center.
    assert_eq!(PdfAnnotState::new().bar_dock, DockEdge::Top);

    // Each edge center sits centered along its axis with BAR_INSET margin.
    assert_eq!(ui::dock_center(DockEdge::Top, sw, sh), [600.0, ui::BAR_INSET + 21.0]);
    assert_eq!(ui::dock_center(DockEdge::Bottom, sw, sh), [600.0, 800.0 - ui::BAR_INSET - 21.0]);
    assert_eq!(ui::dock_center(DockEdge::Left, sw, sh), [ui::BAR_INSET + 21.0, 400.0]);
    assert_eq!(ui::dock_center(DockEdge::Right, sw, sh), [1200.0 - ui::BAR_INSET - 21.0, 400.0]);

    // Nearest edge picks all 4 sides cleanly.
    assert_eq!(ui::nearest_dock_edge([600.0, 80.0], sw, sh, DockEdge::Bottom), DockEdge::Top);
    assert_eq!(ui::nearest_dock_edge([600.0, 740.0], sw, sh, DockEdge::Top), DockEdge::Bottom);
    assert_eq!(ui::nearest_dock_edge([80.0, 400.0], sw, sh, DockEdge::Top), DockEdge::Left);
    assert_eq!(ui::nearest_dock_edge([1120.0, 400.0], sw, sh, DockEdge::Top), DockEdge::Right);

    // Hysteresis keeps the current edge when hovering right at the midpoint.
    assert_eq!(ui::nearest_dock_edge([600.0, 400.0], sw, sh, DockEdge::Top), DockEdge::Top);
    assert_eq!(ui::nearest_dock_edge([600.0, 400.0], sw, sh, DockEdge::Bottom), DockEdge::Bottom);

    // Magnetic pull replaced with 1:1 direct drag + velocity flick projection.
    let projected = ui::project_flick_center([600.0, 260.0], [0.0, -1400.0]);
    assert!(projected[1] < 100.0);
    assert_eq!(ui::nearest_dock_edge(projected, sw, sh, DockEdge::Bottom), DockEdge::Top);
    let side_flick = ui::project_flick_center([380.0, 400.0], [-1800.0, 0.0]);
    assert_eq!(ui::nearest_dock_edge(side_flick, sw, sh, DockEdge::Top), DockEdge::Left);
    // Zero velocity leaves center untouched.
    assert_eq!(ui::project_flick_center([600.0, 400.0], [0.0, 0.0]), [600.0, 400.0]);

    // Drag geometry continuity: grabbing the left edge of the horizontal bar and crossing
    // the collapse threshold must NEVER teleport the outer anchor (only +1 px move).
    let start = ui::dock_center(DockEdge::Top, sw, sh);
    let grab = [-200.0, 0.0];
    let (a_pre, sz_pre, off_pre) = ui::drag_bar_geometry(
        DockEdge::Top,
        AnnotTool::Highlighter,
        start,
        grab,
        11.0,
        0.0,
        false,
        sw,
        sh,
    );
    let (a_col, sz_col, off_col) = ui::drag_bar_geometry(
        DockEdge::Top,
        AnnotTool::Highlighter,
        start,
        grab,
        12.0,
        0.0,
        true,
        sw,
        sh,
    );
    // Anchor advances smoothly by exactly 1 px across the collapse threshold.
    assert!((a_col[0] - a_pre[0] - 1.0).abs() < 0.001);
    assert_eq!(sz_pre, h_sz);
    assert_eq!(sz_col, [ui::BAR_THICKNESS, ui::BAR_THICKNESS]);
    // At t=0 before inner offset spring moves, drawn top-left moves by only 1 px (no -208px jump).
    assert!(((a_col[0] + off_pre[0]) - (a_pre[0] + off_pre[0]) - 1.0).abs() < 0.001);
    // At t=1 after inner offset spring settles, the 42x42 orb is dead-center under the pointer.
    assert!(((a_col[0] + off_col[0] + sz_col[0] * 0.5) - a_col[0]).abs() < 0.001);

    // Collapsed orb can reach all the way into the vertical edge band.
    let (orb, _, _) = ui::drag_bar_geometry(
        DockEdge::Top,
        AnnotTool::Highlighter,
        start,
        grab,
        -380.0,
        120.0,
        true,
        sw,
        sh,
    );
    assert_eq!(orb[0], ui::BAR_THICKNESS * 0.5 + 8.0);
    assert_eq!(orb[1], start[1] + 120.0);
    assert_eq!(ui::nearest_dock_edge(orb, sw, sh, DockEdge::Top), DockEdge::Left);
}
