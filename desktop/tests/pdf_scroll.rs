//! Exercise Rune's retained image path independently of the display server and GPU.
//! The icon, page raster and transparent ink mask have different sizes and lifetimes.
use rune::render::cpu_boot::{self, Scene, Target};
use rune::{Cx, El, Env, Pixels, RendererKind, Runtime, ScrollSpec, col, el};

#[derive(Clone)]
struct Reader {
    icon: Pixels,
    page: Pixels,
    ink: Pixels,
    zoom: f32,
}

fn solid(w: u32, h: u32, rgba: [u8; 4]) -> Pixels {
    let px = Pixels::new();
    px.set(w, h, rgba.repeat((w * h) as usize));
    px
}

fn view(r: &Reader, _: &mut Cx<Reader>) -> El {
    let w = 192. * r.zoom;
    let h = 320. * r.zoom;
    col()
        .size(256., 160.)
        .child(el().size(24., 24.).shrink_by(0.).pixels(&r.icon))
        .child(
            col()
                .key("reader")
                .size(256., 136.)
                .shrink_by(0.)
                .scroll(ScrollSpec::default())
                .child(
                    el().size(w, h)
                        .shrink_by(0.)
                        .child(el().size(w, h).absolute(0., 0.).pixels(&r.page))
                        .child(el().size(20., h).absolute(70., 0.).pixels(&r.ink))
                        .child(el().size(20., 12.).absolute(100., 50.).pixels(&r.icon)),
                ),
        )
}

fn samples(rt: &Runtime<Reader>) -> [[u8; 4]; 4] {
    let core = rt.core();
    let mut frame = vec![0; 256 * 160 * 4];
    let scene = Scene::new(
        &core.instances,
        &core.text.atlas,
        &core.images,
        (256, 160),
        [0., 0., 0., 1.],
    )
    .spatial_nodes(core.spatial_nodes());
    cpu_boot::paint(&scene, &mut Target::new(&mut frame, 256, 160), 1).unwrap();
    [(12, 12), (50, 80), (80, 80), (110, 80)].map(|(x, y)| {
        let i = (y * 256 + x) * 4;
        frame[i..i + 4].try_into().unwrap()
    })
}

#[test]
fn visible_images_survive_scrolling_and_rest() {
    for zoom in [1.08, 1.0, 1.25] {
        let (mut rt, _) = viewport(zoom, RendererKind::Cpu);
        // CPU target is BGRA. The fourth probe must move off the red marker.
        let [icon, page, ink, marker] = samples(&rt);
        let expected = [icon, page, ink];
        assert_eq!(marker, icon);
        assert!(
            expected[0][2] > 200 && expected[1][1] > 200 && expected[2][0] > 180,
            "{expected:?}"
        );
        let id = *rt.core().scroll.scrolls.keys().next().unwrap();
        for step in 1..=120 {
            rt.core_mut().scroll.scrolls.get_mut(&id).unwrap().offset = step as f64;
            rt.frame(1. / 60.);
            let actual = samples(&rt);
            assert_eq!(actual[..3], expected, "zoom {zoom} frame {step}");
            if step == 120 {
                assert_eq!(actual[3], page, "content never scrolled");
            }
        }
        rt.core_mut().rest();
        assert_eq!(samples(&rt)[..3], expected, "zoom {zoom} after rest");
    }
}

fn viewport(zoom: f32, kind: RendererKind) -> (Runtime<Reader>, Reader) {
    let reader = Reader {
        icon: solid(24, 24, [255, 0, 0, 255]),
        page: solid(192, 320, [0, 255, 0, 255]),
        ink: solid(20, 320, [0, 0, 255, 220]),
        zoom,
    };
    let mut rt = Runtime::new(reader.clone(), view, (256., 160.), Env::new(true, 1.));
    rt.set_renderer_kind(kind);
    rt.frame(0.);
    rt.frame(1. / 60.);
    (rt, reader)
}

// Rune does not retain CPU samples in GPU mode. Check the actual atlas entries
// that back the draws, including a brief scroll followed immediately by idle.
#[test]
fn gpu_scroll_keeps_visible_textures() {
    for frames in [1, 120] {
        let (mut rt, images) = viewport(1.08, RendererKind::Gpu);
        let id = *rt.core().scroll.scrolls.keys().next().unwrap();
        let check = |rt: &Runtime<Reader>| {
            let atlas = &rt.core().images;
            assert!(atlas.has_slot(&images.icon, 0), "toolbar icon evicted");
            assert!(atlas.has_slot(&images.page, 0), "page evicted");
            assert!(atlas.has_slot(&images.ink, 0), "ink evicted");
        };
        check(&rt);
        for step in 1..=frames {
            rt.core_mut().scroll.scrolls.get_mut(&id).unwrap().offset = step as f64;
            rt.frame(1. / 60.);
            check(&rt);
        }
        rt.core_mut().rest();
        check(&rt);
    }
}
