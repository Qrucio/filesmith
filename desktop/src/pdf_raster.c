// Optional Linux preview backend. Resolve Poppler GLib and its Cairo dependency
// together so installations with only poppler-utils can still use pdftoppm.
#include <dlfcn.h>
#include <math.h>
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
static void *(*poppler_page_get_annot_mapping)(void *);
static void (*poppler_page_free_annot_mapping)(void *);
static int (*poppler_annot_get_annot_type)(void *);
static int (*poppler_annot_get_flags)(void *);
static void (*poppler_annot_set_flags)(void *, int);
static void *(*cairo_image_surface_create_for_data)(unsigned char *, int, int, int, int);
static void *(*cairo_create)(void *);
static void (*cairo_translate)(void *, double, double);
static void (*cairo_scale)(void *, double, double);
static void (*cairo_surface_flush)(void *);
static int (*cairo_status)(void *);
static void (*cairo_destroy)(void *);
static void (*cairo_surface_destroy)(void *);

// Called exactly once through Rust's OnceLock, before any document opens.
int fs_pdf_init(const char *library_path) {
    void *lib = dlopen(library_path, RTLD_LOCAL | RTLD_LAZY);
    if (!lib) return 0;
#define LOAD(name) if (!(name = dlsym(lib, #name))) { dlclose(lib); return 0; }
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
    // Optional annotation hiding so the reader can render markup annotations in a
    // fast interactive overlay without baking them into the base raster.
    poppler_page_get_annot_mapping = dlsym(lib, "poppler_page_get_annot_mapping");
    poppler_page_free_annot_mapping = dlsym(lib, "poppler_page_free_annot_mapping");
    poppler_annot_get_annot_type = dlsym(lib, "poppler_annot_get_annot_type");
    poppler_annot_get_flags = dlsym(lib, "poppler_annot_get_flags");
    poppler_annot_set_flags = dlsym(lib, "poppler_annot_set_flags");
    return 1;
}

int fs_pdf_has_hide_markup(void) {
    return poppler_page_get_annot_mapping && poppler_page_free_annot_mapping &&
           poppler_annot_get_annot_type && poppler_annot_get_flags &&
           poppler_annot_set_flags;
}

typedef struct FsGList {
    void *data;
    struct FsGList *next;
    struct FsGList *prev;
} FsGList;

typedef struct {
    double x1, y1, x2, y2;
} FsPopplerRect;

typedef struct {
    FsPopplerRect area;
    void *annot;
} FsPopplerAnnotMapping;

typedef struct {
    void *annot;
    int flags;
} FsSavedAnnotFlag;

static void fs_set_markup_hidden(
    void *page,
    FsGList **list_out,
    FsSavedAnnotFlag **saved_out,
    int *count_out
) {
    *list_out = NULL;
    *saved_out = NULL;
    *count_out = 0;
    if (!fs_pdf_has_hide_markup()) return;
    FsGList *list = poppler_page_get_annot_mapping(page);
    if (!list) return;
    int cap = 0;
    for (FsGList *cur = list; cur != NULL; cur = cur->next) {
        FsPopplerAnnotMapping *m = (FsPopplerAnnotMapping *)cur->data;
        if (!m || !m->annot) continue;
        // POPPLER_ANNOT_HIGHLIGHT(9), UNDERLINE(10), STRIKE_OUT(12), INK(15)
        int type = poppler_annot_get_annot_type(m->annot);
        if (type != 9 && type != 10 && type != 12 && type != 15) continue;
        int flags = poppler_annot_get_flags(m->annot);
        if (flags & 2) continue; // Already POPPLER_ANNOT_FLAG_HIDDEN
        if (*count_out >= cap) {
            int next_cap = cap == 0 ? 16 : cap * 2;
            FsSavedAnnotFlag *tmp = realloc(*saved_out, (size_t)next_cap * sizeof(FsSavedAnnotFlag));
            if (!tmp) break;
            *saved_out = tmp;
            cap = next_cap;
        }
        (*saved_out)[(*count_out)++] = (FsSavedAnnotFlag){m->annot, flags};
        poppler_annot_set_flags(m->annot, flags | 2);
    }
    if (*count_out > 0) {
        // Keep the mapping list alive until after restore so PopplerAnnot refs stay valid.
        *list_out = list;
    } else {
        poppler_page_free_annot_mapping(list);
    }
}

static void fs_restore_markup_flags(FsGList *list, FsSavedAnnotFlag *saved, int count) {
    if (saved) {
        for (int i = 0; i < count; i++) {
            poppler_annot_set_flags(saved[i].annot, saved[i].flags);
        }
        free(saved);
    }
    if (list) {
        poppler_page_free_annot_mapping(list);
    }
}

void *fs_pdf_open(const char *path) {
    char *uri = g_filename_to_uri(path, NULL, NULL);
    if (!uri) return NULL;
    void *doc = poppler_document_new_from_file(uri, NULL, NULL);
    g_free(uri);
    return doc;
}

void fs_pdf_close(void *doc) { g_object_unref(doc); }

// Rust owns the pixel buffer throughout. The opaque white background means
// Cairo's native-endian ARGB32 needs no alpha unpremultiplication.
int fs_pdf_draw(void *doc, int index, int w, int h, int full_w, int full_h, int x, int y, int hide_markup, unsigned char *rgba) {
    void *page = poppler_document_get_page(doc, index);
    if (!page) return 0;
    double pw = 0, ph = 0;
    poppler_page_get_size(page, &pw, &ph);
    if (!(pw > 0 && ph > 0 && isfinite(pw) && isfinite(ph))) {
        g_object_unref(page);
        return 0;
    }
    FsGList *annot_list = NULL;
    FsSavedAnnotFlag *saved = NULL;
    int saved_count = 0;
    if (hide_markup) {
        fs_set_markup_hidden(page, &annot_list, &saved, &saved_count);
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
    if (annot_list || saved) {
        fs_restore_markup_flags(annot_list, saved, saved_count);
    }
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
