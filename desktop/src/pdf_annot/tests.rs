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
fn empty_ink_allocates_no_mask_and_highlighter_retracing_preserves_opacity() {
    let page_pt = (612.0, 792.0);
    assert!(raster::raster_ink_mask(&[], 4., 0, 200., 260., 1., page_pt).is_none());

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

    // LRU stroke-mask cache must never exceed MAX_CACHED_STROKES even across 50 pages.
    let mut cache = ui::OverlayCache::default();
    let mut queried = 0usize;
    for slot in 0..50 {
        for a in ann.page_annots(slot) {
            if matches!(a.kind, AnnotKind::Ink { .. }) {
                assert!(cache.stroke_mask(a, 0, 400.0, 520.0, 1.0, page_pt).is_some());
                queried += 1;
            }
        }
    }
    assert!(queried > ui::MAX_CACHED_STROKES);
    assert_eq!(cache.len(), ui::MAX_CACHED_STROKES);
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

#[test]
fn smooth_ink_uses_beziers_in_raster_and_pdf_and_respects_bitmap_limits() {
    let (ow, oh) = PdfAnnotState::live_stroke_size(1600., 1200., 2.);
    assert!(ow.max(oh) as f64 <= MAX_LIVE_EDGE);
    assert!((ow * oh) as f64 <= MAX_LIVE_PIXELS + MAX_LIVE_EDGE);

    // A 3-point L-bend should smooth inside the corner (midpoint between p0/p1 -> p1/p2)
    // and emit a cubic Bezier `c` operator in the saved PDF appearance stream.
    let corner_pts = Box::new([
        NormPoint::new(0.2, 0.2),
        NormPoint::new(0.8, 0.2),
        NormPoint::new(0.8, 0.8),
    ]);
    let mut ann = PdfAnnotState::new();
    ann.add_annotation(
        0,
        PEN_COLORS[1].1,
        1.0,
        AnnotKind::Ink {
            highlighter: false,
            width_pt: 4.0,
            strokes: Box::new([corner_pts.clone()]),
        },
        (612.0, 792.0),
    );
    let (rect, w, h, buf, capped) =
        raster::raster_ink_mask(&[corner_pts], 4., 0, 612., 792., 2., (612., 792.)).unwrap();
    assert!(!capped);
    assert!(w < 1224 && h < 1584, "mask should cover only the stroke");
    let alpha = |x: f32, y: f32| {
        let col = ((x - rect.x) / rect.w * w as f32) as u32;
        let row = ((y - rect.y) / rect.h * h as f32) as u32;
        buf[((row * w + col) * 4 + 3) as usize]
    };
    // The quadratic midpoint is painted while the original sharp corner stays clear.
    assert!(alpha(0.725, 0.275) > 200);
    assert_eq!(alpha(0.8, 0.2), 0);

    // Saved PDF appearance stream emits cubic Bezier `c` operator for >= 3 points.
    let (_dir, path) = make_test_pdf(&[([0, 0, 612, 792], None, 0)]);
    pdf_io::save_pdf_with_annotations(&path, &path, &ann.pages, &ann.deleted_source_objs).unwrap();
    let doc = Document::load(&path).unwrap();
    let page1 = doc.get_pages()[&1];
    let annot_oid = doc
        .get_dictionary(page1)
        .unwrap()
        .get(b"Annots")
        .unwrap()
        .as_array()
        .unwrap()[0]
        .as_reference()
        .unwrap();
    let ap_oid = doc
        .get_dictionary(annot_oid)
        .unwrap()
        .get(b"AP")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"N")
        .unwrap()
        .as_reference()
        .unwrap();
    let ap_stream = doc.get_object(ap_oid).unwrap().as_stream().unwrap();
    let text = String::from_utf8_lossy(&ap_stream.content);
    assert!(text.contains(" c\n"), "expected cubic Bezier `c` op in AP stream, got:\n{text}");
}

#[test]
fn metadata_round_trip_and_orphaned_popup_cleanup() {
    // Verify ISO 32000-1 UTC PDF date formatting on Unix epoch & known leap-year timestamp.
    let epoch = std::time::UNIX_EPOCH;
    assert_eq!(pdf_io::format_pdf_date(epoch), "D:19700101000000Z");
    let ts = epoch + std::time::Duration::from_secs(1_709_164_800); // 2024-02-29 00:00:00 UTC
    assert_eq!(pdf_io::format_pdf_date(ts), "D:20240229000000Z");

    // Build a 2-page PDF with an existing Highlight + linked /Popup + unrelated /Link on page 1.
    let (_dir, path) = make_test_pdf(&[([0, 0, 612, 792], None, 0), ([0, 0, 612, 792], None, 0)]);
    let mut doc = Document::load(&path).unwrap();
    let page1 = doc.get_pages()[&1];
    let hl_oid = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Highlight",
        "Rect" => vec![50.into(), 700.into(), 200.into(), 720.into()],
        "QuadPoints" => vec![50.into(), 720.into(), 200.into(), 720.into(), 50.into(), 700.into(), 200.into(), 700.into()],
        "C" => vec![1.0_f32.into(), 0.9_f32.into(), 0.2_f32.into()],
        "CA" => 0.55_f32,
        "Contents" => Object::string_literal("Key finding"),
        "T" => Object::string_literal("Reviewer"),
        "M" => Object::string_literal("D:20240229000000Z"),
    });
    let popup_oid = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Popup",
        "Rect" => vec![210.into(), 650.into(), 360.into(), 720.into()],
        "Parent" => hl_oid,
    });
    let link_oid = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![10.into(), 10.into(), 90.into(), 30.into()],
    });
    doc.get_dictionary_mut(page1).unwrap().set(
        "Annots",
        vec![
            Object::Reference(hl_oid),
            Object::Reference(popup_oid),
            Object::Reference(link_oid),
        ],
    );
    doc.save(&path).unwrap();

    // Load preserves /Contents, /T, and /M.
    let loaded = pdf_io::load_annotations(&path).unwrap();
    let hl = &loaded[&0][0];
    assert_eq!(hl.contents.as_deref(), Some("Key finding"));
    assert_eq!(hl.author.as_deref(), Some("Reviewer"));
    assert_eq!(hl.modified.as_deref(), Some("D:20240229000000Z"));

    // Updating a saved highlight with Unicode note round-trips through UTF-16BE cleanly,
    // and deletes the orphaned /Popup while preserving /Link.
    let mut ann = PdfAnnotState::new();
    ann.set_loaded(loaded);
    let id = ann.page_annots(0)[0].id;
    let deleted_src = ann.page_annots(0)[0].source_obj.unwrap();
    ann.pages.get_mut(&0).unwrap()[0].contents = Some("Café — verified ✓".into());
    ann.pages.get_mut(&0).unwrap()[0].in_base_raster = false;
    ann.deleted_source_objs.insert(deleted_src);
    ann.dirty_base_pages.insert(0);

    pdf_io::save_pdf_with_annotations(&path, &path, &ann.pages, &ann.deleted_source_objs).unwrap();
    let saved = Document::load(&path).unwrap();
    let saved_annots = saved
        .get_dictionary(saved.get_pages()[&1])
        .unwrap()
        .get(b"Annots")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(saved_annots.len(), 2, "expected Link + updated Highlight (Popup dropped)");
    let reloaded = pdf_io::load_annotations(&path).unwrap();
    assert_eq!(reloaded[&0][0].contents.as_deref(), Some("Café — verified ✓"));
    assert_eq!(reloaded[&0][0].author.as_deref(), Some("Reviewer"));
    assert_eq!(id, reloaded[&0][0].id);
}

#[test]
fn per_page_stale_invalidation_keeps_unchanged_pages_resident() {
    use crate::{State, engine::Kind};
    let (_dir, path) = make_test_pdf(&[([0, 0, 612, 792], None, 0), ([0, 0, 612, 792], None, 0)]);
    let mut s = State::empty();
    let mut d = State::make_doc(1, Some(path.clone()), "doc".into(), Kind::Pdf);
    d.loading = false;
    d.data.pages = vec![(1, 0), (2, 0)];
    d.pdf_page_renders.insert((1, 0), (rune::Pixels::new(), 800));
    d.pdf_page_renders.insert((2, 0), (rune::Pixels::new(), 800));

    let mut ann = PdfAnnotState::new();
    ann.add_annotation(
        1, // page 2 only!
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

    ui::save_pdf_to_path(&mut s, 1, path, false).unwrap();
    let d = &s.docs[0];
    // Both previous renders stay visible (no blur flash!).
    assert!(d.pdf_page_renders.contains_key(&(1, 0)));
    assert!(d.pdf_page_renders.contains_key(&(2, 0)));
    if crate::pdf_raster::hides_markup() {
        // Native Poppler renderer hides markup in memory, so saving does not need to
        // mark main reader pages stale at all.
        assert!(d.pdf_stale_pages.is_empty());
        assert_eq!(d.pdf_render_gen, 0);
    } else {
        // Fallback renderer only marks page 2 stale for background refresh.
        assert!(!d.pdf_stale_pages.contains(&(1, 0)));
        assert!(d.pdf_stale_pages.contains(&(2, 0)));
        assert_eq!(d.pdf_render_gen, 1);
    }
}

#[test]
fn floating_bar_anchors_above_or_below_and_clamps_to_viewport() {
    let bar = [292.0, 38.0];
    // Plenty of room above -> sits centered 8px above selection.
    let [x, y] = ui::floating_bar_pos([300.0, 260.0, 120.0, 18.0], bar, 0.0, 44.0, 1000.0, 700.0, 64.0);
    assert!((x - 214.0).abs() < 0.01);
    assert!((y - 214.0).abs() < 0.01);

    // Near top clearance -> flips neatly below selection.
    let [_, y_below] = ui::floating_bar_pos([300.0, 120.0, 120.0, 18.0], bar, 0.0, 44.0, 1000.0, 700.0, 64.0);
    assert!((y_below - 146.0).abs() < 0.01);

    // Near left/right edge -> clamped cleanly inside viewport margin.
    let [x_left, _] = ui::floating_bar_pos([0.0, 300.0, 40.0, 18.0], bar, 168.0, 44.0, 800.0, 700.0, 14.0);
    assert_eq!(x_left, 178.0);
    let [x_right, _] = ui::floating_bar_pos([950.0, 300.0, 40.0, 18.0], bar, 168.0, 44.0, 800.0, 700.0, 14.0);
    assert_eq!(x_right, 168.0 + 800.0 - 292.0 - 10.0);
}

#[test]
fn raster_ink_mask_is_tight_white_alpha_and_cache_drops_on_erase() {
    let page_pt = (612.0, 792.0);
    let strokes = [Box::new([
        NormPoint::new(0.2, 0.7),
        NormPoint::new(0.4, 0.7),
    ]) as Box<[NormPoint]>];
    let (rect, mw, mh, rgba, capped) =
        raster::raster_ink_mask(&strokes, 6.0, 0, 400.0, 520.0, 1.0, page_pt)
            .expect("expected tight ink mask");
    assert!(!capped);
    assert!(rect.w < 0.3 && rect.h < 0.1, "expected tight bbox, got {rect:?}");
    assert!(mw < 140 && mh < 60, "expected compact mask texture, got {mw}x{mh}");
    assert!(rgba.chunks_exact(4).all(|p| p[0] == 255 && p[1] == 255 && p[2] == 255));
    let mid_a = rgba[((mh / 2) * mw + (mw / 2)) as usize * 4 + 3];
    assert!(mid_a > 200, "expected painted center alpha, got {mid_a}");
    assert_eq!(rgba[3], 0, "expected transparent padded corner");

    let mut ann = PdfAnnotState::new();
    let keep_id = ann.add_annotation(
        0,
        PEN_COLORS[1].1,
        1.0,
        AnnotKind::Ink {
            highlighter: false,
            width_pt: 6.0,
            strokes: Box::new(strokes.clone()),
        },
        page_pt,
    );
    let drop_id = ann.add_annotation(
        0,
        PEN_COLORS[2].1,
        1.0,
        AnnotKind::Ink {
            highlighter: false,
            width_pt: 6.0,
            strokes: Box::new([Box::new([
                NormPoint::new(0.2, 0.2),
                NormPoint::new(0.5, 0.2),
            ])]),
        },
        page_pt,
    );
    let mut cache = ui::OverlayCache::default();
    let keep_a = &ann.page_annots(0)[0];
    let drop_a = &ann.page_annots(0)[1];
    assert!(cache.stroke_mask(keep_a, 0, 400.0, 520.0, 1.0, page_pt).is_some());
    assert!(cache.stroke_mask(drop_a, 0, 400.0, 520.0, 1.0, page_pt).is_some());
    assert_eq!(cache.len(), 2);

    assert!(ann.remove_by_id(0, drop_id, true).is_some());
    cache.remove(drop_id);
    assert_eq!(cache.len(), 1);
    assert_eq!(ann.page_annots(0)[0].id, keep_id);
}

#[test]
fn swept_eraser_catches_thin_strokes_between_pointer_samples() {
    let page_pt = (612.0, 792.0);
    let mut ann = PdfAnnotState::new();
    let s1 = ann.add_annotation(
        0,
        PEN_COLORS[0].1,
        1.0,
        AnnotKind::Ink {
            highlighter: false,
            width_pt: 1.5,
            strokes: Box::new([Box::new([
                NormPoint::new(0.30, 0.2),
                NormPoint::new(0.30, 0.8),
            ])]),
        },
        page_pt,
    );
    let s2 = ann.add_annotation(
        0,
        PEN_COLORS[1].1,
        1.0,
        AnnotKind::Ink {
            highlighter: false,
            width_pt: 1.5,
            strokes: Box::new([Box::new([
                NormPoint::new(0.50, 0.2),
                NormPoint::new(0.50, 0.8),
            ])]),
        },
        page_pt,
    );
    // Single fast swipe jumping cleanly over both vertical thin lines.
    let hits = pick_annotations_along_segment(
        ann.page_annots(0),
        NormPoint::new(0.10, 0.50),
        NormPoint::new(0.70, 0.50),
        9.0,
        page_pt,
    );
    assert!(hits.contains(&s1), "expected swept eraser to catch s1, got {hits:?}");
    assert!(hits.contains(&s2), "expected swept eraser to catch s2, got {hits:?}");
    // Endpoint-only pick would have missed both.
    assert!(pick_annotation(ann.page_annots(0), NormPoint::new(0.10, 0.50), 9.0, page_pt).is_none());
    assert!(pick_annotation(ann.page_annots(0), NormPoint::new(0.70, 0.50), 9.0, page_pt).is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn poppler_hides_markup_on_main_pages_while_preserving_thumbnails() {
    let (_dir, plain_path) = make_test_pdf(&[([0, 0, 612, 792], None, 0)]);
    if !crate::pdf_raster::hides_markup() {
        return;
    }
    let hl_path = _dir.path().join("highlighted.pdf");
    let mut ann = PdfAnnotState::new();
    ann.add_annotation(
        0,
        HIGHLIGHT_COLORS[0].1,
        0.85,
        AnnotKind::Markup {
            kind: MarkupKind::Highlight,
            rects: Box::new([PdfRect::clamped(0.2, 0.2, 0.8, 0.6)]),
        },
        (612.0, 792.0),
    );
    pdf_io::save_pdf_with_annotations(&plain_path, &hl_path, &ann.pages, &ann.deleted_source_objs)
        .unwrap();

    // Use separate pools per file path (Renderers caches one PopplerDocument per Doc).
    let plain_pool = crate::pdf_raster::Renderers::default();
    let hl_pool = crate::pdf_raster::Renderers::default();
    let plain_main = plain_pool.render(&plain_path, (1, 0), 200, false, 612.0 / 792.0).unwrap();
    let hl_main = hl_pool.render(&hl_path, (1, 0), 200, false, 612.0 / 792.0).unwrap();
    assert_eq!(
        plain_main.as_raw(),
        hl_main.as_raw(),
        "main reader page must hide markup annotations cleanly"
    );

    // Same pooled handle rendering a thumbnail (small=true) must still paint the highlight
    // because original Poppler annotation flags were restored after rendering the main page.
    let plain_thumb = plain_pool.render(&plain_path, (1, 0), 200, true, 612.0 / 792.0).unwrap();
    let hl_thumb = hl_pool.render(&hl_path, (1, 0), 200, true, 612.0 / 792.0).unwrap();
    assert_eq!(plain_thumb.dimensions(), hl_thumb.dimensions());
    assert_ne!(
        plain_thumb.as_raw(),
        hl_thumb.as_raw(),
        "thumbnail render must still show saved highlight after flag restore"
    );
}

#[test]
fn custom_cursors_are_visible_and_centered() {
    let (ew, eh, ergba, ehot) = raster::build_eraser_cursor(20.0);
    assert_eq!(ew, eh);
    assert_eq!(ergba.len(), (ew * eh * 4) as usize);
    assert_eq!(ehot, [ew / 2, eh / 2]);
    assert!(ergba.chunks_exact(4).any(|p| p[3] > 200));

    let (pw, ph, prgba, phot) = raster::build_nib_cursor([26, 115, 232], 6.0, false);
    assert_eq!(pw, ph);
    assert_eq!(prgba.len(), (pw * ph * 4) as usize);
    assert_eq!(phot, [pw / 2, ph / 2]);
    assert!(prgba.chunks_exact(4).any(|p| p[3] > 200));
}

#[test]
fn tool_shortcuts_auto_open_bar_cycle_color_and_step_width() {
    use crate::{State, engine::Kind};
    use rune::{Key, Mods, Tx};

    let mut s = State::empty();
    let mut d = State::make_doc(1, None, "doc".into(), Kind::Pdf);
    d.loading = false;
    s.docs.push(d);
    s.active = Some(0);
    let mut tx = Tx::default();

    // Pressing P / H / E auto-opens the toolbar and switches tools.
    assert!(ui::key(&mut s, &Key::Text("p".into()), Mods::default(), &mut tx));
    let ann = s.docs[0].pdf_annots.as_ref().unwrap();
    assert!(ann.toolbar_open);
    assert_eq!(ann.tool, AnnotTool::Pen);

    // `]` increases width, `[` decreases width.
    let w0 = ann.pen_width_pt;
    assert!(ui::key(&mut s, &Key::Text("]".into()), Mods::default(), &mut tx));
    assert!(s.docs[0].pdf_annots.as_ref().unwrap().pen_width_pt > w0);
    assert!(ui::key(&mut s, &Key::Text("[".into()), Mods::default(), &mut tx));
    assert_eq!(s.docs[0].pdf_annots.as_ref().unwrap().pen_width_pt, w0);

    // `c` cycles pen color.
    let c0 = s.docs[0].pdf_annots.as_ref().unwrap().pen_color;
    assert!(ui::key(&mut s, &Key::Text("c".into()), Mods::default(), &mut tx));
    assert_ne!(s.docs[0].pdf_annots.as_ref().unwrap().pen_color, c0);

    // `e` switches to Eraser, `h` switches to Highlighter, `v` back to Select.
    assert!(ui::key(&mut s, &Key::Text("e".into()), Mods::default(), &mut tx));
    assert_eq!(s.docs[0].pdf_annots.as_ref().unwrap().tool, AnnotTool::Eraser);
    assert!(ui::key(&mut s, &Key::Text("h".into()), Mods::default(), &mut tx));
    assert_eq!(s.docs[0].pdf_annots.as_ref().unwrap().tool, AnnotTool::Highlighter);
    assert!(ui::key(&mut s, &Key::Text("v".into()), Mods::default(), &mut tx));
    assert_eq!(s.docs[0].pdf_annots.as_ref().unwrap().tool, AnnotTool::Select);

    // Esc closes the bar when already in Select mode.
    assert!(ui::key(&mut s, &Key::Escape, Mods::default(), &mut tx));
    assert!(!s.docs[0].pdf_annots.as_ref().unwrap().toolbar_open);
}

#[test]
fn pdf_reader_uses_current_palette() {
    let strip_comments = |src: &str| -> String {
        src.lines()
            .filter_map(|line| {
                let code = line.split("//").next().unwrap_or("");
                (!code.trim().is_empty()).then_some(code)
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    let ui_src = strip_comments(include_str!("ui.rs"));
    let view_src = strip_comments(include_str!("../pdf_view.rs"));

    // Keep the cool cobalt design language — guard against old orange hex regressions.
    let theme_src = strip_comments(include_str!("../ui.rs"));
    let viewer_src = strip_comments(include_str!("../viewer.rs"));
    for (name, code) in [
        ("pdf_view.rs", &view_src),
        ("viewer.rs", &viewer_src),
        ("pdf_annot/ui.rs", &ui_src),
    ] {
        for hex in ["#ff8f2b", "#ff9b42", "#ff9419", "#b05400", "#f5b942"] {
            assert!(!code.contains(hex), "{name} still contains legacy orange color {hex}");
        }
    }
    assert!(
        !theme_src.contains("#ff9b42") && !theme_src.contains("#c2410c"),
        "Theme::new accent must use the new cobalt palette instead of legacy orange"
    );
}

// --- Floating bar snap/dock release animation regression tests ---

fn make_pdf_state_for_bar_test() -> (crate::State, u64) {
    let mut s = crate::State::empty();
    let mut d = crate::State::make_doc(1, None, "doc".into(), crate::engine::Kind::Pdf);
    d.loading = false;
    let mut ann = PdfAnnotState::new();
    ann.toolbar_open = true;
    ann.bar_dock = DockEdge::Top;
    d.pdf_annots = Some(ann);
    s.docs.push(d);
    s.active = Some(0);
    (s, 1)
}

fn make_drag(phase: rune::Phase, dx: f32, dy: f32, w: f32, h: f32, cancelled: bool) -> rune::Drag {
    rune::Drag {
        phase,
        start_x: w * 0.5,
        start_y: h * 0.5,
        x: w * 0.5 + dx,
        y: h * 0.5 + dy,
        dx,
        dy,
        w,
        h,
        data: 0.0,
        data_xy: [0.0; 2],
        data_rect: [0.0; 4],
        clicks: 1,
        cancelled,
        escaped: false,
        rtl: false,
        touch: false,
        window: [w * 0.5 + dx, h * 0.5 + dy],
        screen: None,
        edge: None,
        press_mods: rune::Mods::default(),
        velocity: [0.0; 2],
        time: 0.0,
        frame_id: 0,
        telemetry: Default::default(),
    }
}

#[test]
fn bar_drag_move_clears_instant_so_midscreen_release_always_animates() {
    use rune::{Phase, Tx};

    let (mut s, doc_id) = make_pdf_state_for_bar_test();
    let (sw, sh) = (1000.0, 800.0);
    let [bw, bh] = ui::bar_size(DockEdge::Top, AnnotTool::Select);

    let mut tx_down = Tx::default();
    let mut d_down = make_drag(Phase::Down, 0.0, 0.0, bw, bh, false);
    ui::handle_bar_drag(&mut s, doc_id, &mut d_down, sw, sh, &mut tx_down);
    assert!(tx_down.live_only);

    // Pre-threshold slop move: Rune's `invoke_drag` calls `tx.instant()` automatically.
    let mut tx_slop = Tx::default();
    tx_slop.instant();
    let mut d_slop = make_drag(Phase::Move, 2.0, 2.0, bw, bh, false);
    ui::handle_bar_drag(&mut s, doc_id, &mut d_slop, sw, sh, &mut tx_slop);
    assert!(
        !tx_slop.commit.snaps(),
        "pre-threshold move must clear Rune's automatic instant flag so same-frame releases animate"
    );
    assert!(tx_slop.live_only);

    // Drag to mid-screen (snap_target stays Top throughout later moves).
    let mut tx_m1 = Tx::default();
    tx_m1.instant();
    let mut d_m1 = make_drag(Phase::Move, 0.0, 260.0, bw, bh, false);
    ui::handle_bar_drag(&mut s, doc_id, &mut d_m1, sw, sh, &mut tx_m1);
    assert!(tx_m1.asked_motion);
    assert!(!tx_m1.commit.snaps());
    assert!(s.docs[0].pdf_annots.as_ref().unwrap().bar_drag.unwrap().collapsed);

    // Subsequent move in open space where `snap_target` does NOT change.
    let mut tx_m2 = Tx::default();
    tx_m2.instant();
    let mut d_m2 = make_drag(Phase::Move, 4.0, 264.0, bw, bh, false);
    ui::handle_bar_drag(&mut s, doc_id, &mut d_m2, sw, sh, &mut tx_m2);
    assert!(
        tx_m2.asked_motion && !tx_m2.commit.snaps(),
        "every active drag move must clear Commit::Instant so same-frame Phase::Up never teleports"
    );

    // Release from mid-screen -> must animate smoothly back to dock edge.
    let mut tx_up = Tx::default();
    let mut d_up = make_drag(Phase::Up, 4.0, 264.0, bw, bh, false);
    ui::handle_bar_drag(&mut s, doc_id, &mut d_up, sw, sh, &mut tx_up);
    assert!(tx_up.asked_motion);
    assert!(!tx_up.commit.snaps());
    assert!(s.docs[0].pdf_annots.as_ref().unwrap().bar_drag.is_none());

    // Simulate Rune's queue::merge across [slop Move, active Move, Up] in a single frame.
    let merged = tx_slop.commit.merge(tx_m2.commit).merge(tx_up.commit);
    assert!(
        !merged.snaps(),
        "merged same-frame drag move + release must animate, never snap"
    );
}

#[test]
fn bar_drag_plain_click_stays_quiet_and_cancelled_drag_animates_home() {
    use rune::{Phase, Tx};

    let (mut s, doc_id) = make_pdf_state_for_bar_test();
    let (sw, sh) = (1000.0, 800.0);
    let [bw, bh] = ui::bar_size(DockEdge::Top, AnnotTool::Select);

    // Plain click without exceeding drag threshold stays live-only.
    let mut tx = Tx::default();
    ui::handle_bar_drag(&mut s, doc_id, &mut make_drag(Phase::Down, 0.0, 0.0, bw, bh, false), sw, sh, &mut tx);
    let mut tx_up = Tx::default();
    ui::handle_bar_drag(&mut s, doc_id, &mut make_drag(Phase::Up, 1.0, 1.0, bw, bh, false), sw, sh, &mut tx_up);
    assert!(tx_up.live_only);
    assert_eq!(s.docs[0].pdf_annots.as_ref().unwrap().bar_dock, DockEdge::Top);

    // Cancelled drag from near bottom keeps origin DockEdge::Top and animates home.
    let mut tx_d = Tx::default();
    ui::handle_bar_drag(&mut s, doc_id, &mut make_drag(Phase::Down, 0.0, 0.0, bw, bh, false), sw, sh, &mut tx_d);
    let mut tx_m = Tx::default();
    tx_m.instant();
    ui::handle_bar_drag(&mut s, doc_id, &mut make_drag(Phase::Move, 0.0, 680.0, bw, bh, false), sw, sh, &mut tx_m);
    let mut tx_c = Tx::default();
    ui::handle_bar_drag(&mut s, doc_id, &mut make_drag(Phase::Up, 0.0, 680.0, bw, bh, true), sw, sh, &mut tx_c);
    assert!(tx_c.asked_motion && !tx_c.commit.snaps());
    assert_eq!(s.docs[0].pdf_annots.as_ref().unwrap().bar_dock, DockEdge::Top);
}

#[test]
fn bar_drag_drops_stale_flick_velocity_after_pause() {
    use rune::{Phase, Tx};

    let (mut s, doc_id) = make_pdf_state_for_bar_test();
    let (sw, sh) = (1000.0, 800.0);
    let [bw, bh] = ui::bar_size(DockEdge::Top, AnnotTool::Select);

    let mut tx_d = Tx::default();
    ui::handle_bar_drag(&mut s, doc_id, &mut make_drag(Phase::Down, 0.0, 0.0, bw, bh, false), sw, sh, &mut tx_d);
    let mut tx_m = Tx::default();
    ui::handle_bar_drag(&mut s, doc_id, &mut make_drag(Phase::Move, 0.0, 260.0, bw, bh, false), sw, sh, &mut tx_m);
    // Simulate a fast downward velocity sampled 0.5s ago (user paused before releasing).
    {
        let bd = s.docs[0].pdf_annots.as_mut().unwrap().bar_drag.as_mut().unwrap();
        bd.velocity = [0.0, 4000.0];
        bd.last_time = -0.5;
        bd.snap_target = DockEdge::Top;
    }
    let mut tx_u = Tx::default();
    ui::handle_bar_drag(&mut s, doc_id, &mut make_drag(Phase::Up, 0.0, 260.0, bw, bh, false), sw, sh, &mut tx_u);
    assert_eq!(
        s.docs[0].pdf_annots.as_ref().unwrap().bar_dock,
        DockEdge::Top,
        "stale velocity after pausing must not fling the bar to the bottom edge"
    );
}

// --- Hold-to-snap shape recognition tests ---

const LETTER: (f32, f32) = (612.0, 792.0);

fn pt_n(x: f32, y: f32, page_pt: (f32, f32)) -> NormPoint {
    NormPoint::clamped(x / page_pt.0, y / page_pt.1)
}

fn line_pts(a: [f32; 2], b: [f32; 2], n: usize, wobble: f32, page_pt: (f32, f32)) -> Vec<NormPoint> {
    (0..n)
        .map(|i| {
            let t = i as f32 / (n - 1).max(1) as f32;
            let x = a[0] + (b[0] - a[0]) * t;
            let y = a[1] + (b[1] - a[1]) * t + wobble * (t * std::f32::consts::PI * 3.0).sin();
            pt_n(x, y, page_pt)
        })
        .collect()
}

fn poly_pts(verts: &[[f32; 2]], steps_per_edge: usize, wobble: f32, page_pt: (f32, f32)) -> Vec<NormPoint> {
    let mut out = Vec::new();
    for i in 0..verts.len() {
        let a = verts[i];
        let b = verts[(i + 1) % verts.len()];
        for s in 0..steps_per_edge {
            let t = s as f32 / steps_per_edge as f32;
            let phase = (i * steps_per_edge + s) as f32 * 0.7;
            out.push(pt_n(
                a[0] + (b[0] - a[0]) * t + wobble * phase.sin(),
                a[1] + (b[1] - a[1]) * t + wobble * phase.cos(),
                page_pt,
            ));
        }
    }
    out.push(out[0]);
    out
}

fn ellipse_pts(
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    angle: f32,
    n: usize,
    wobble: f32,
    page_pt: (f32, f32),
) -> Vec<NormPoint> {
    let (s, cs) = angle.sin_cos();
    (0..=n)
        .map(|i| {
            let t = (i as f32 / n as f32) * std::f32::consts::TAU;
            let r_mod = 1.0 + wobble * (t * 5.0).sin();
            let lx = rx * r_mod * t.cos();
            let ly = ry * r_mod * t.sin();
            pt_n(cx + lx * cs - ly * s, cy + lx * s + ly * cs, page_pt)
        })
        .collect()
}

#[test]
fn shape_recognizer_lines_with_hv45_and_free_angles() {
    // Slightly tilted horizontal line snaps dead-flat.
    let horiz = line_pts([100.0, 200.0], [320.0, 212.0], 24, 1.5, LETTER);
    match shape::recognize_shape(&horiz, LETTER) {
        Some(shape::RecognizedShape::Line { start, end, .. }) => {
            assert!((start.y - end.y).abs() < 1e-4, "expected horizontal snap, got {start:?} -> {end:?}");
        }
        other => panic!("expected horizontal Line, got {other:?}"),
    }

    // Slightly tilted vertical line snaps dead-vertical.
    let vert = line_pts([200.0, 120.0], [210.0, 340.0], 24, 1.0, LETTER);
    match shape::recognize_shape(&vert, LETTER) {
        Some(shape::RecognizedShape::Line { start, end, .. }) => {
            assert!((start.x - end.x).abs() < 1e-4, "expected vertical snap, got {start:?} -> {end:?}");
        }
        other => panic!("expected vertical Line, got {other:?}"),
    }

    // Near-45° diagonal snaps cleanly to 45°.
    let diag = line_pts([100.0, 100.0], [250.0, 238.0], 24, 1.0, LETTER);
    match shape::recognize_shape(&diag, LETTER) {
        Some(shape::RecognizedShape::Line { start, end, .. }) => {
            let dx = (end.x - start.x) * LETTER.0;
            let dy = (end.y - start.y) * LETTER.1;
            assert!((dx - dy).abs() < 1.0, "expected 45° snap, got dx={dx} dy={dy}");
        }
        other => panic!("expected 45° Line, got {other:?}"),
    }

    // Free angle (~22°) preserves angle without snapping.
    let free = line_pts([100.0, 100.0], [285.0, 175.0], 24, 0.5, LETTER);
    match shape::recognize_shape(&free, LETTER) {
        Some(shape::RecognizedShape::Line { start, end, .. }) => {
            let dx = (end.x - start.x) * LETTER.0;
            let dy = (end.y - start.y) * LETTER.1;
            let ang = dy.atan2(dx).to_degrees();
            assert!((ang - 22.0).abs() < 2.0, "expected ~22° free line, got {ang}°");
        }
        other => panic!("expected free Line, got {other:?}"),
    }
}

#[test]
fn shape_recognizer_arrows_end_and_start_emit_three_sharp_strokes() {
    // Shaft left->right, then V-barb at the right tip.
    let mut arrow = line_pts([100.0, 300.0], [280.0, 305.0], 20, 0.8, LETTER);
    arrow.extend(line_pts([280.0, 305.0], [248.0, 286.0], 6, 0.3, LETTER));
    arrow.extend(line_pts([248.0, 286.0], [280.0, 305.0], 5, 0.2, LETTER));
    arrow.extend(line_pts([280.0, 305.0], [248.0, 324.0], 6, 0.3, LETTER));
    let Some(shape::RecognizedShape::Arrow { tail, tip }) = shape::recognize_shape(&arrow, LETTER) else {
        panic!("expected Arrow recognition");
    };
    assert!((tail.y - tip.y).abs() < 1e-4, "expected horizontal arrow snap");
    assert!(tip.x > tail.x);
    let strokes = shape::RecognizedShape::Arrow { tail, tip }.to_strokes(LETTER);
    assert_eq!(strokes.len(), 3, "arrow emits 3 separate 2-pt strokes for crisp barbs");
    assert!(strokes.iter().all(|st| st.len() == 2));

    // Reversed (single-hook barb at start of stroke).
    arrow.reverse();
    assert!(matches!(
        shape::recognize_shape(&arrow, LETTER),
        Some(shape::RecognizedShape::Arrow { .. })
    ));
}

#[test]
fn shape_recognizer_rect_square_circle_ellipse_triangle_diamond() {
    // Wide rectangle.
    let rect = poly_pts(
        &[[100.0, 100.0], [300.0, 105.0], [295.0, 200.0], [98.0, 196.0]],
        10,
        1.2,
        LETTER,
    );
    match shape::recognize_shape(&rect, LETTER) {
        Some(shape::RecognizedShape::Rect { half_w_pt, half_h_pt, angle, .. }) => {
            assert!(angle.abs() < 1e-3, "slightly tilted rect should snap axis-aligned");
            assert!(half_w_pt > half_h_pt * 1.5);
        }
        other => panic!("expected Rect, got {other:?}"),
    }

    // Near-square snaps cleanly to equal sides.
    let sq = poly_pts(
        &[[120.0, 120.0], [246.0, 120.0], [246.0, 236.0], [120.0, 236.0]],
        10,
        1.0,
        LETTER,
    );
    match shape::recognize_shape(&sq, LETTER) {
        Some(shape::RecognizedShape::Rect { half_w_pt, half_h_pt, .. }) => {
            assert!((half_w_pt - half_h_pt).abs() < 1e-3, "expected square snap, got {half_w_pt}x{half_h_pt}");
        }
        other => panic!("expected Square Rect, got {other:?}"),
    }

    // Wobbly circle snaps to true circle on BOTH portrait and landscape pages.
    for page_pt in [LETTER, (960.0, 540.0)] {
        let circ = ellipse_pts(260.0, 260.0, 72.0, 66.0, 0.0, 48, 0.04, page_pt);
        match shape::recognize_shape(&circ, page_pt) {
            Some(shape::RecognizedShape::Ellipse { rx_pt, ry_pt, .. }) => {
                assert!(
                    (rx_pt - ry_pt).abs() < 1e-3,
                    "expected circle snap on {page_pt:?}, got rx={rx_pt} ry={ry_pt}"
                );
            }
            other => panic!("expected Circle on {page_pt:?}, got {other:?}"),
        }
    }

    // Ellipse (2:1).
    let oval = ellipse_pts(300.0, 300.0, 110.0, 55.0, 0.0, 48, 0.025, LETTER);
    match shape::recognize_shape(&oval, LETTER) {
        Some(shape::RecognizedShape::Ellipse { rx_pt, ry_pt, .. }) => {
            assert!(rx_pt > ry_pt * 1.6, "expected ellipse ratio, got rx={rx_pt} ry={ry_pt}");
        }
        other => panic!("expected Ellipse, got {other:?}"),
    }

    // Triangle with slightly tilted base levels cleanly.
    let tri = poly_pts(&[[150.0, 300.0], [270.0, 306.0], [210.0, 180.0]], 12, 0.8, LETTER);
    match shape::recognize_shape(&tri, LETTER) {
        Some(shape::RecognizedShape::Polygon { vertices, .. }) => {
            assert_eq!(vertices.len(), 3);
        }
        other => panic!("expected Triangle Polygon, got {other:?}"),
    }

    // Diamond / rhombus.
    let diamond = poly_pts(&[[200.0, 120.0], [270.0, 200.0], [200.0, 280.0], [130.0, 200.0]], 10, 0.8, LETTER);
    match shape::recognize_shape(&diamond, LETTER) {
        Some(shape::RecognizedShape::Polygon { vertices, .. }) => {
            assert_eq!(vertices.len(), 4);
        }
        other => panic!("expected Diamond Polygon, got {other:?}"),
    }
}

#[test]
fn shape_recognizer_rejects_short_strokes_curves_and_scribbles() {
    // Tiny dot/comma.
    let short = line_pts([100.0, 100.0], [108.0, 104.0], 4, 0.0, LETTER);
    assert!(shape::recognize_shape(&short, LETTER).is_none());

    // Open S-curve (normal handwriting).
    let s_curve: Vec<NormPoint> = (0..40)
        .map(|i| {
            let t = i as f32 / 39.0;
            pt_n(120.0 + t * 90.0, 200.0 + (t * std::f32::consts::TAU).sin() * 28.0, LETTER)
        })
        .collect();
    assert!(shape::recognize_shape(&s_curve, LETTER).is_none());

    // Messy zig-zag scribble.
    let scribble: Vec<NormPoint> = (0..60)
        .map(|i| {
            let x = 100.0 + i as f32 * 4.5;
            let y = 200.0 + if i % 2 == 0 { -35.0 } else { 35.0 } + (i as f32 * 1.3).sin() * 18.0;
            pt_n(x, y, LETTER)
        })
        .collect();
    assert!(shape::recognize_shape(&scribble, LETTER).is_none());

    // Multi-loop spiral.
    let spiral: Vec<NormPoint> = (0..90)
        .map(|i| {
            let a = i as f32 * 0.25;
            let r = 10.0 + i as f32 * 0.7;
            pt_n(250.0 + r * a.cos(), 250.0 + r * a.sin(), LETTER)
        })
        .collect();
    assert!(shape::recognize_shape(&spiral, LETTER).is_none());
}

#[test]
fn sharp_corners_stay_crisp_in_shape_detection_and_pdf_appearance_stream() {
    let (_dir, src) = make_test_pdf(&[([0, 0, 612, 792], None, 0)]);
    let dest = _dir.path().join("shapes.pdf");

    let rect = shape::RecognizedShape::Rect {
        center: NormPoint::new(0.5, 0.5),
        half_w_pt: 100.0,
        half_h_pt: 60.0,
        angle: 0.0,
        anchor: NormPoint::new(0.3, 0.4),
    };
    let rect_strokes = rect.to_strokes(LETTER);
    assert!(
        shape::is_sharp_polyline(&rect_strokes[0], LETTER),
        "rectangle must be classified as sharp-cornered"
    );

    let oval = shape::RecognizedShape::Ellipse {
        center: NormPoint::new(0.5, 0.5),
        rx_pt: 80.0,
        ry_pt: 50.0,
        angle: 0.0,
        anchor: NormPoint::new(0.35, 0.42),
    };
    let oval_strokes = oval.to_strokes(LETTER);
    assert!(
        !shape::is_sharp_polyline(&oval_strokes[0], LETTER),
        "ellipse must stay on the smooth cubic spline path"
    );

    let mut ann = PdfAnnotState::new();
    let rid = ann.add_annotation(
        0,
        PEN_COLORS[1].1,
        1.0,
        AnnotKind::Ink {
            highlighter: false,
            width_pt: 2.5,
            strokes: rect_strokes,
        },
        LETTER,
    );
    let oid = ann.add_annotation(
        0,
        PEN_COLORS[2].1,
        1.0,
        AnnotKind::Ink {
            highlighter: false,
            width_pt: 2.5,
            strokes: oval_strokes,
        },
        LETTER,
    );
    let written = pdf_io::save_pdf_with_annotations(&src, &dest, &ann.pages, &HashSet::new()).unwrap();
    let saved = Document::load(&dest).unwrap();

    let stream_text = |id: u64| -> String {
        let dict = saved.get_dictionary(written[&id]).unwrap();
        let ap_id = dict
            .get(b"AP")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"N")
            .unwrap()
            .as_reference()
            .unwrap();
        let stream = saved.get_object(ap_id).unwrap().as_stream().unwrap();
        let bytes = stream.decompressed_content().unwrap_or_else(|_| stream.content.clone());
        String::from_utf8(bytes).unwrap()
    };

    let r_ap = stream_text(rid);
    assert!(
        r_ap.contains("\nh\n") || r_ap.contains(" h\n"),
        "rectangle AP stream must close sharply with h: {r_ap}"
    );
    assert!(!r_ap.contains(" c\n"), "rectangle AP stream must NOT round corners with cubic Bezier: {r_ap}");

    let o_ap = stream_text(oid);
    assert!(o_ap.contains(" c\n"), "ellipse AP stream must emit smooth cubic Beziers: {o_ap}");
}

#[test]
fn shape_morph_and_post_snap_reshape_math() {
    let raw = line_pts([100.0, 200.0], [300.0, 220.0], 20, 8.0, LETTER);
    let target = shape::RecognizedShape::Line {
        start: pt_n(100.0, 200.0, LETTER),
        end: pt_n(300.0, 200.0, LETTER),
        allow_45_snap: true,
    };
    let s0 = shape::morphed_shape_strokes(&target, &raw, 0.0, LETTER);
    let s_mid = shape::morphed_shape_strokes(&target, &raw, 0.5, LETTER);
    let s1 = shape::morphed_shape_strokes(&target, &raw, 1.0, LETTER);
    assert_eq!(s1[0].len(), 2);
    assert!((s1[0][1].y - pt_n(300.0, 200.0, LETTER).y).abs() < 1e-4);
    assert!(s0[0].len() >= 10);
    // Mid-morph is strictly between start and target in y.
    let mid_y = s_mid[0].last().unwrap().y;
    let raw_y = raw.last().unwrap().y;
    let tgt_y = s1[0][1].y;
    assert!(mid_y < raw_y && mid_y > tgt_y);

    // Rect live reshape keeps anchor corner fixed and applies soft square snap near 1:1.
    let anchor = pt_n(100.0, 100.0, LETTER);
    let mut rect = shape::RecognizedShape::Rect {
        center: pt_n(160.0, 140.0, LETTER),
        half_w_pt: 60.0,
        half_h_pt: 40.0,
        angle: 0.0,
        anchor,
    };
    rect.reshape(pt_n(204.0, 198.0, LETTER), LETTER);
    match rect {
        shape::RecognizedShape::Rect { half_w_pt, half_h_pt, .. } => {
            assert!((half_w_pt - half_h_pt).abs() < 1e-3, "near-square reshape snaps to square");
        }
        _ => unreachable!(),
    }

    // Polygon reshape scales smoothly around centroid.
    let mut tri = shape::RecognizedShape::Polygon {
        vertices: vec![pt_n(200.0, 150.0, LETTER), pt_n(250.0, 250.0, LETTER), pt_n(150.0, 250.0, LETTER)],
        base_vertices: vec![pt_n(200.0, 150.0, LETTER), pt_n(250.0, 250.0, LETTER), pt_n(150.0, 250.0, LETTER)],
        center: pt_n(200.0, 216.7, LETTER),
        base_handle_pt: [-50.0, 33.3],
    };
    tri.reshape(pt_n(100.0, 283.3, LETTER), LETTER);
    if let shape::RecognizedShape::Polygon { vertices, .. } = tri {
        let base_span = (250.0 - 150.0) / LETTER.0;
        let new_span = (vertices[1].x - vertices[2].x).abs();
        assert!(new_span > base_span * 1.5, "polygon reshape should scale outward");
    }
}

#[test]
fn highlighter_hold_snaps_to_text_words_multiline_and_falls_back_to_line() {
    use crate::pdf_text::PdfTextRun;

    let runs = vec![
        PdfTextRun::from_words_for_test(
            PdfRect::clamped(0.10, 0.20, 0.70, 0.222),
            &[(0.10, 0.20), (0.22, 0.34), (0.36, 0.50), (0.52, 0.70)],
            LETTER.0,
        ),
        PdfTextRun::from_words_for_test(
            PdfRect::clamped(0.10, 0.24, 0.70, 0.262),
            &[(0.10, 0.21), (0.23, 0.37), (0.39, 0.54), (0.56, 0.70)],
            LETTER.0,
        ),
    ];

    // Partial wavy sweep over words 2 and 3 of line 1 snaps tightly to those word boundaries.
    let partial = vec![
        NormPoint::new(0.24, 0.205),
        NormPoint::new(0.35, 0.220),
        NormPoint::new(0.48, 0.208),
    ];
    let snapped = shape::snap_highlighter_to_text(&partial, 18.0, LETTER, &runs).unwrap();
    assert_eq!(snapped.len(), 1);
    assert!((snapped[0].x - 0.22).abs() < 1e-3);
    assert!((snapped[0].x + snapped[0].w - 0.50).abs() < 1e-3);

    // Multi-line diagonal sweep snaps cleanly onto both lines.
    let multi = vec![NormPoint::new(0.25, 0.21), NormPoint::new(0.55, 0.25)];
    let snapped_multi = shape::snap_highlighter_to_text(&multi, 18.0, LETTER, &runs).unwrap();
    assert_eq!(snapped_multi.len(), 2);

    // Margin sweep with no text nearby returns None and falls back to straight snapped line.
    let blank = line_pts([450.0, 620.0], [560.0, 628.0], 12, 3.0, LETTER);
    assert!(shape::snap_highlighter_to_text(&blank, 18.0, LETTER, &runs).is_none());
    match shape::recognize_highlighter_line(&blank, LETTER) {
        Some(shape::RecognizedShape::Line { start, end, allow_45_snap }) => {
            assert!(!allow_45_snap);
            assert!((start.y - end.y).abs() < 1e-4, "highlighter fallback snaps horizontal");
        }
        other => panic!("expected straight highlighter Line fallback, got {other:?}"),
    }

    // Live post-snap text reshape expands cleanly across both lines.
    let reshaped = shape::reshape_highlighter_text(
        NormPoint::new(0.24, 0.21),
        NormPoint::new(0.60, 0.25),
        18.0,
        LETTER,
        &runs,
    )
    .unwrap();
    assert_eq!(reshaped.len(), 2);
}

#[test]
fn hold_dwell_state_machine_and_poll_trigger_snap() {
    use rune::Tx;

    let mut st = shape::ShapeLiveState::new(pt_n(100.0, 200.0, LETTER), 1.0);
    // Tiny tremor within HOLD_STILL_RADIUS_PT keeps original hold_since.
    assert!(!st.track_move(pt_n(103.0, 201.0, LETTER), 1.2, LETTER));
    assert_eq!(st.hold_since, 1.0);
    // Larger move resets hold_anchor, hold_since, and attempted.
    st.attempted = true;
    assert!(st.track_move(pt_n(140.0, 200.0, LETTER), 1.5, LETTER));
    assert_eq!(st.hold_since, 1.5);
    assert!(!st.attempted);

    // End-to-end poll wakeup triggers Pen line snap after PEN_HOLD_SECS.
    let mut s = crate::State::empty();
    let mut d = crate::State::make_doc(1, None, "doc".into(), crate::engine::Kind::Pdf);
    d.loading = false;
    let mut ann = PdfAnnotState::new();
    let mut live = LiveStroke::begin(
        0,
        0,
        false,
        PEN_COLORS[1].1,
        1.0,
        3.0,
        LETTER,
        (300, 388),
        pt_n(60.0, 200.0, LETTER),
    );
    for p in line_pts([60.0, 200.0], [260.0, 208.0], 16, 1.0, LETTER).into_iter().skip(1) {
        live.push_point(p);
    }
    live.shape = Some(shape::ShapeLiveState::new(pt_n(260.0, 208.0, LETTER), 2.0));
    ann.live_stroke = Some(live);
    d.pdf_annots = Some(ann);
    s.docs.push(d);
    s.active = Some(0);

    let mut tx = Tx::default();
    // Before dwell expires: still unsnapped.
    assert!(!ui::poll(&mut s, 2.20, &mut tx));
    assert!(
        s.docs[0]
            .pdf_annots
            .as_ref()
            .unwrap()
            .live_stroke
            .as_ref()
            .unwrap()
            .shape
            .as_ref()
            .unwrap()
            .snapped
            .is_none()
    );
    // After PEN_HOLD_SECS: snaps cleanly without rebuilding the view!
    assert!(!ui::poll(&mut s, 2.0 + shape::PEN_HOLD_SECS + 0.02, &mut tx));
    assert!(tx.live_only);
    let snapped = s.docs[0]
        .pdf_annots
        .as_ref()
        .unwrap()
        .live_stroke
        .as_ref()
        .unwrap()
        .shape
        .as_ref()
        .unwrap()
        .snapped
        .as_ref()
        .expect("expected poll to trigger shape snap");
    assert!(matches!(snapped.result, shape::SnapResult::Shape(shape::RecognizedShape::Line { .. })));
}

#[test]
fn reorder_save_preserves_inherited_page_attrs_and_remaps_doc_metadata() {
    use lopdf::{Document, Object, dictionary};

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("nested.pdf");
    let dest = dir.path().join("reordered.pdf");

    // Build a 3-page PDF where pages 1 and 2 inherit MediaBox + Rotate from an intermediate /Pages node.
    let mut doc = Document::with_version("1.5");
    let root_id = doc.new_object_id();
    let branch_id = doc.new_object_id();
    let c1 = doc.add_object(lopdf::Stream::new(dictionary! {}, Vec::new()));
    let c2 = doc.add_object(lopdf::Stream::new(dictionary! {}, Vec::new()));
    let c3 = doc.add_object(lopdf::Stream::new(dictionary! {}, Vec::new()));
    let p1 = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => branch_id,
        "Contents" => c1,
    });
    let p2 = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => branch_id,
        "Contents" => c2,
    });
    let p3 = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => root_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Contents" => c3,
    });
    doc.objects.insert(
        branch_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Parent" => root_id,
            "Kids" => vec![p1.into(), p2.into()],
            "Count" => 2,
            "MediaBox" => vec![0.into(), 0.into(), 842.into(), 595.into()],
            "Rotate" => 90,
        }),
    );
    doc.objects.insert(
        root_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![branch_id.into(), p3.into()],
            "Count" => 3,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => root_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.save(&src).unwrap();

    let mut s = crate::State::empty();
    let mut d = crate::State::make_doc(42, Some(src.clone()), "nested".into(), crate::engine::Kind::Pdf);
    d.loading = false;
    // Delete page 1 and swap remaining pages to [3, 2].
    d.data.pages = vec![(3, 0), (2, 0)];
    d.pdf_pages_dirty = true;
    d.pdf_ratios = vec![1.0, 2.0, 3.0];
    d.pdf_meta.sizes = vec![(100., 100.), (842., 595.), (612., 792.)];
    d.pdf_texts = vec!["one".into(), "two".into(), "three".into()];
    d.pdf_meta.outline = vec![
        (0, "First".into(), 1),
        (0, "Second".into(), 2),
        (0, "Third".into(), 3),
    ];
    let gen_before = d.pdf_render_gen;
    s.docs.push(d);
    s.active = Some(0);

    ui::save_pdf_to_path(&mut s, 42, dest.clone(), true).unwrap();

    let saved = Document::load(&dest).unwrap();
    let saved_pages = saved.get_pages();
    assert_eq!(saved_pages.len(), 2);
    // Page 2 (originally page 2, now second page) must have kept its inherited A4-landscape box and /Rotate 90.
    let p2_box = pdf_io::page_box(&saved, saved_pages[&2]);
    assert_eq!(p2_box.rotate, 90);
    assert!((p2_box.x1 - 842.0).abs() < 0.1 && (p2_box.y1 - 595.0).abs() < 0.1);

    let doc_after = s.doc().unwrap();
    assert!(!doc_after.pdf_pages_dirty);
    assert_eq!(doc_after.pdf_render_gen, gen_before.wrapping_add(1));
    assert_eq!(doc_after.data.pages, vec![(1, 0), (2, 0)]);
    assert_eq!(doc_after.pdf_ratios, vec![3.0, 2.0]);
    assert_eq!(doc_after.pdf_meta.sizes, vec![(612., 792.), (842., 595.)]);
    assert_eq!(doc_after.pdf_texts, vec!["three".to_string(), "two".to_string()]);
    assert_eq!(
        doc_after.pdf_meta.outline,
        vec![(0, "Second".into(), 2), (0, "Third".into(), 1)]
    );
}

#[test]
fn selection_change_dismisses_on_cleared_while_dragging_and_keeps_other_page() {
    use rune::Tx;

    let mut s = crate::State::empty();
    let mut d = crate::State::make_doc(
        7,
        None,
        "sel".into(),
        crate::engine::Kind::Pdf,
    );
    d.loading = false;
    let mut ann = PdfAnnotState::new();
    ann.pending_selection = Some(PendingSelection {
        page_slot: 1,
        page_idx: 1,
        rects: vec![PdfRect::clamped(0.1, 0.2, 0.4, 0.24)].into_boxed_slice(),
        text_preview: "hello".into(),
    });
    d.pdf_annots = Some(ann);
    s.docs.push(d);
    s.active = Some(0);

    // Clearing page 1 (slot 0) must not wipe page 2's (slot 1) pending selection.
    let cleared_while_dragging = rune::SelectionChange {
        selection: None,
        lazy: None,
        was: true,
        dragging: true,
    };
    let mut tx_other = Tx::default();
    ui::on_text_selection_change(&mut s, 1, 0, &cleared_while_dragging, &mut tx_other);
    assert!(s.doc().unwrap().pdf_annots.as_ref().unwrap().pending_selection.is_some());

    // Clearing page 2 (slot 1) while `dragging == true` (click-to-deselect pointer-down)
    // must immediately dismiss `pending_selection`.
    let mut tx_same = Tx::default();
    ui::on_text_selection_change(&mut s, 2, 1, &cleared_while_dragging, &mut tx_same);
    assert!(s.doc().unwrap().pdf_annots.as_ref().unwrap().pending_selection.is_none());

    // A non-cleared dragging update also hides a stale picker for that slot.
    s.doc_mut().unwrap().pdf_annots.as_mut().unwrap().pending_selection = Some(PendingSelection {
        page_slot: 1,
        page_idx: 1,
        rects: vec![PdfRect::clamped(0.1, 0.2, 0.4, 0.24)].into_boxed_slice(),
        text_preview: "again".into(),
    });
    let new_drag = rune::SelectionChange {
        selection: None,
        lazy: None,
        was: false,
        dragging: true,
    };
    let mut tx_drag = Tx::default();
    ui::on_text_selection_change(&mut s, 2, 1, &new_drag, &mut tx_drag);
    assert!(s.doc().unwrap().pdf_annots.as_ref().unwrap().pending_selection.is_none());

    // Empty/non-selectable result (no rects, `selection: None`, `was: false`) also clears
    // any stale picker for that slot.
    s.doc_mut().unwrap().pdf_annots.as_mut().unwrap().pending_selection = Some(PendingSelection {
        page_slot: 1,
        page_idx: 1,
        rects: vec![PdfRect::clamped(0.1, 0.2, 0.4, 0.24)].into_boxed_slice(),
        text_preview: "stale".into(),
    });
    let empty_sel = rune::SelectionChange {
        selection: None,
        lazy: None,
        was: false,
        dragging: false,
    };
    let mut tx_empty = Tx::default();
    ui::on_text_selection_change(&mut s, 2, 1, &empty_sel, &mut tx_empty);
    assert!(s.doc().unwrap().pdf_annots.as_ref().unwrap().pending_selection.is_none());
}
