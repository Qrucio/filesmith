// Optional Linux preview backend. Resolve Poppler GLib and its Cairo dependency
// together so installations with only poppler-utils can still use pdftoppm.
#include <dlfcn.h>
#include <math.h>
#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>

static char *(*g_filename_to_uri)(const char *, const char *, void *);
static void (*g_free)(void *);
static void (*g_object_unref)(void *);
static void *(*poppler_document_new_from_file)(const char *, const char *, void *);
static int (*poppler_document_get_n_pages)(void *);
static void *(*poppler_document_get_page)(void *, int);
static void (*poppler_page_get_size)(void *, double *, double *);
static void (*poppler_page_render)(void *, void *);
static void *(*cairo_image_surface_create_for_data)(unsigned char *, int, int, int, int);
static void *(*cairo_create)(void *);
static void (*cairo_translate)(void *, double, double);
static void (*cairo_scale)(void *, double, double);
static void (*cairo_surface_flush)(void *);
static int (*cairo_status)(void *);
static void (*cairo_destroy)(void *);
static void (*cairo_surface_destroy)(void *);

static pthread_once_t init = PTHREAD_ONCE_INIT;
static int available;
static void load_api(void) {
    void *lib = dlopen("libpoppler-glib.so.8", RTLD_LOCAL | RTLD_LAZY);
    if (!lib) return;
#define LOAD(name) if (!(name = dlsym(lib, #name))) { dlclose(lib); return; }
    LOAD(g_filename_to_uri)
    LOAD(g_free)
    LOAD(g_object_unref)
    LOAD(poppler_document_new_from_file)
    LOAD(poppler_document_get_n_pages)
    LOAD(poppler_document_get_page)
    LOAD(poppler_page_get_size)
    LOAD(poppler_page_render)
    LOAD(cairo_image_surface_create_for_data)
    LOAD(cairo_create)
    LOAD(cairo_translate)
    LOAD(cairo_scale)
    LOAD(cairo_surface_flush)
    LOAD(cairo_status)
    LOAD(cairo_destroy)
    LOAD(cairo_surface_destroy)
#undef LOAD
    available = 1;
}

void *fs_pdf_open(const char *path) {
    pthread_once(&init, load_api);
    if (!available) return NULL;
    char *uri = g_filename_to_uri(path, NULL, NULL);
    if (!uri) return NULL;
    void *doc = poppler_document_new_from_file(uri, NULL, NULL);
    g_free(uri);
    return doc;
}

void fs_pdf_close(void *doc) { g_object_unref(doc); }

// Rust owns the pixel buffer throughout. The opaque white background means
// Cairo's native-endian ARGB32 needs no alpha unpremultiplication.
int fs_pdf_draw(void *doc, int index, int w, int h, int full_w, int full_h, int x, int y, unsigned char *rgba) {
    void *page = poppler_document_get_page(doc, index);
    if (!page) return 0;
    double pw = 0, ph = 0;
    poppler_page_get_size(page, &pw, &ph);
    if (!(pw > 0 && ph > 0 && isfinite(pw) && isfinite(ph))) {
        g_object_unref(page);
        return 0;
    }
    void *surface = cairo_image_surface_create_for_data(rgba, 0, w, h, w * 4);
    void *cr = cairo_create(surface);
    cairo_translate(cr, -x, -y);
    cairo_scale(cr, full_w / pw, full_h / ph);
    poppler_page_render(page, cr);
    cairo_surface_flush(surface);
    int ok = cairo_status(cr) == 0;
    cairo_destroy(cr);
    cairo_surface_destroy(surface);
    g_object_unref(page);
    for (int i = 0; i < w * h; i++, rgba += 4) {
#if __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__
        unsigned char b = rgba[0];
        rgba[0] = rgba[2];
        rgba[2] = b;
#else
        rgba[0] = rgba[1];
        rgba[1] = rgba[2];
        rgba[2] = rgba[3];
        rgba[3] = 255;
#endif
    }
    return ok;
}

// Read page boxes without walking the streams, fonts, images or outline.
int fs_pdf_count(void *doc) { return poppler_document_get_n_pages(doc); }
int fs_pdf_size(void *doc, int index, double *w, double *h) {
    void *page = poppler_document_get_page(doc, index);
    if (!page) return 0;
    poppler_page_get_size(page, w, h);
    g_object_unref(page);
    return *w>0 && *h>0 && isfinite(*w) && isfinite(*h);
}
