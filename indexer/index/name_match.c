#include "name_match.h"

#include <limits.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#ifdef __APPLE__
#include <CoreFoundation/CFString.h>

static char *fold_unicode(const char *text, size_t length) {
    CFStringRef input = CFStringCreateWithBytes(NULL, (const UInt8 *)text, (CFIndex)length,
                                                kCFStringEncodingUTF8, false);
    if (!input) return NULL;
    CFMutableStringRef value = CFStringCreateMutableCopy(NULL, 0, input);
    CFRelease(input);
    if (!value) return NULL;
    CFStringLowercase(value, NULL);
    CFStringNormalize(value, kCFStringNormalizationFormC);
    CFIndex bytes = CFStringGetMaximumSizeForEncoding(CFStringGetLength(value), kCFStringEncodingUTF8) + 1;
    char *result = bytes > 0 ? malloc((size_t)bytes) : NULL;
    if (result && !CFStringGetCString(value, result, bytes, kCFStringEncodingUTF8)) {
        free(result);
        result = NULL;
    }
    CFRelease(value);
    return result;
}
#elif defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>

// Most Windows filename components fit in 255 UTF-16 units. Avoid three
// size queries and intermediate heap allocations on each fold.
// A long name, expanding mapping or failed conversion takes the general path.
static int fold_component(const char *text, int length, char *out, int capacity) {
    WCHAR input[256], lower[256];
    int count = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text, length, input, 256);
    if (count <= 0) return 0;
    count = LCMapStringEx(LOCALE_NAME_INVARIANT, LCMAP_LOWERCASE, input, count, lower, 256, NULL, NULL, 0);
    if (count <= 0) return 0;
    // Use the same normalization bound as the general path. Windows can
    // underestimate it on expanding inputs, which must keep their saved key.
    int bound = NormalizeString(NormalizationC, lower, count, NULL, 0);
    if (bound <= 0 || bound > 256) return 0;
    count = NormalizeString(NormalizationC, lower, count, input, bound);
    if (count <= 0) return 0;
    // Conversion may partially fill a short destination. Leave the caller's
    // fallback bytes intact until the complete result fits.
    char encoded[3 * 256];
    int bytes = WideCharToMultiByte(CP_UTF8, 0, input, count, encoded, (int)sizeof(encoded), NULL, NULL);
    if (bytes <= 0 || bytes > capacity) return 0;
    memcpy(out, encoded, bytes);
    return bytes;
}

static char *fold_unicode(const char *text, size_t length) {
    int count = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text, (int)length, NULL, 0);
    WCHAR *input = NULL, *lower = NULL, *normal = NULL;
    char *result = NULL;
    if (!count) return NULL;
    input = malloc(sizeof(WCHAR) * count);
    if (!input || !MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text, (int)length, input, count)) goto done;
    int size = LCMapStringEx(LOCALE_NAME_INVARIANT, LCMAP_LOWERCASE, input, count, NULL, 0, NULL, NULL, 0);
    if (size <= 0) goto done;
    lower = malloc(sizeof(WCHAR) * size);
    if (!lower || !LCMapStringEx(LOCALE_NAME_INVARIANT, LCMAP_LOWERCASE, input, count, lower, size, NULL, NULL, 0)) goto done;
    count = NormalizeString(NormalizationC, lower, size, NULL, 0);
    if (count <= 0) goto done;
    normal = malloc(sizeof(WCHAR) * count);
    if (!normal) goto done;
    count = NormalizeString(NormalizationC, lower, size, normal, count);
    if (count <= 0) goto done;
    size = WideCharToMultiByte(CP_UTF8, 0, normal, count, NULL, 0, NULL, NULL);
    if (size <= 0) goto done;
    result = malloc((size_t)size + 1);
    if (result) {
        if (WideCharToMultiByte(CP_UTF8, 0, normal, count, result, size, NULL, NULL)) result[size] = 0;
        else { free(result); result = NULL; }
    }
done:
    free(input);
    free(lower);
    free(normal);
    return result;
}
#endif

// Avoid a platform conversion and heap allocation for ordinary ASCII filenames.
char *jffi_fold_buffer(const char *text, size_t length, char *scratch, size_t capacity) {
    if (length > INT_MAX) return NULL;
    char *out = length < capacity ? scratch : malloc(length + 1);
    if (!out) return NULL;
    int unicode = 0;
    for (size_t i = 0; i < length; ++i) {
        unsigned char c = (unsigned char)text[i];
        unicode |= c & 0x80;
        out[i] = (char)(c >= 'A' && c <= 'Z' ? c + ('a' - 'A') : c);
    }
    out[length] = 0;
    if (unicode) {
#ifdef _WIN32
        if (out == scratch && capacity > 1 && capacity <= INT_MAX) {
            int written = fold_component(text, (int)length, out, (int)capacity - 1);
            if (written) {
                out[written] = 0;
                return out;
            }
        }
#endif
        char *value = fold_unicode(text, length);
        if (value) {
            if (out != scratch) free(out);
            return value;
        }
        // Keep invalid native filename bytes searchable as in SQLite lower().
    }
    return out;
}

char *jffi_fold(const char *text, size_t length) {
    return jffi_fold_buffer(text, length, NULL, 0);
}

typedef struct {
    const char *text;
    size_t chars;
    int fuzzy;
} word;

struct jffi_query {
    char *phrase;
    char *words;
    char *filter;
    int short_filter;
    int single_word;
    size_t count;
    uint32_t *first_word_masks;
    word tokens[];
};

static const char *next(const char *s) {
    if (*s) {
        ++s;
        while (((unsigned char)*s & 0xc0) == 0x80) ++s;
    }
    return s;
}

static const char *advance(const char *s, size_t count) {
    while (count--) s = next(s);
    return s;
}

static char *escaped(char *out, const char *start, const char *end) {
    while (start < end) {
        if (*start == '"') *out++ = '"';
        *out++ = *start++;
    }
    return out;
}

static char *quoted(char *out, const char *start, const char *end) {
    *out++ = '"';
    out = escaped(out, start, end);
    *out++ = '"';
    return out;
}

// An edit leaves one half intact. For an even length only the central
// transposition can touch both halves. Include that spelling explicitly,
// so "fiel" probes pairs instead of scanning every name with an f or l.
static size_t token_width(const word *w) {
    return w->fuzzy ? w->chars / 2 : w->chars;
}

static char *candidate(char *out, const word *w) {
    const char *start = w->text, *end = start + strlen(start);
    if (!w->fuzzy) return quoted(out, start, end);
    const size_t width = token_width(w);
    const char *mid = advance(start, width);
    *out++ = '(';
    out = quoted(out, start, mid);
    memcpy(out, " OR ", 4);
    out = quoted(out + 4, advance(start, w->chars - width), end);
    if (w->chars % 2 == 0) {
        const char *left = advance(start, width - 1);
        const char *right = next(mid);
        memcpy(out, " OR (", 5);
        out += 5;
        *out++ = '"';
        out = escaped(escaped(out, start, left), mid, right);
        *out++ = '"';
        memcpy(out, " AND ", 5);
        out += 5;
        *out++ = '"';
        out = escaped(escaped(out, left, mid), right, end);
        *out++ = '"';
        *out++ = ')';
    }
    *out++ = ')';
    return out;
}

// Pick the most selective required word. Other compatible words can
// narrow the same FTS query. Bound expression depth for pasted text.
// Candidate filtering never replaces full verification of every word.
static int make_filter(jffi_query *q) {
    const word *anchor = NULL;
    size_t width = 0;
    for (size_t i = 0; i < q->count; ++i) {
        const word *w = &q->tokens[i];
        size_t n = token_width(w);
        if (n > width || (n == width && !w->fuzzy)) {
            anchor = w;
            width = n;
        }
    }
    if (!anchor) return 1;
    q->short_filter = width < 3;
    // At most eight groups. Each emits up to two copies of its word,
    // with an additional byte for each quote, and < 48 grouping bytes.
    size_t length = strlen(q->phrase);
    if (length > (SIZE_MAX - 8 * 48 - 1) / 4) return 0;
    q->filter = malloc(4 * length + 8 * 48 + 1);
    if (!q->filter) return 0;
    char *out = candidate(q->filter, anchor);
    size_t used = 1;
    for (size_t i = 0; i < q->count && used < 8; ++i) {
        const word *w = &q->tokens[i];
        if (w == anchor || (token_width(w) < 3) != q->short_filter) continue;
        memcpy(out, " AND ", 5);
        out = candidate(out + 5, w);
        ++used;
    }
    *out = 0;
    return 1;
}

jffi_query *jffi_query_new(const char *text, size_t length, int fuzzy) {
    char *phrase = jffi_fold(text, length);
    if (!phrase) return NULL;
    const char *spaces = " \t\r\n\v\f";
    size_t words = 1;
    for (const char *p = phrase; *p; ++p) words += strchr(spaces, *p) != NULL;
    jffi_query *q = calloc(1, sizeof(*q) + words * sizeof(word));
    if (!q) { free(phrase); return NULL; }
    q->phrase = phrase;
    q->words = malloc(strlen(phrase) + 1);
    if (!q->words) { jffi_query_free(q); return NULL; }
    strcpy(q->words, phrase);
    // Keep an unquoted copy for phrase ranking. Treat quotes as syntax
    // only at word boundaries, so names like 12" and an unfinished search
    // keep their literal characters.
    char *out = phrase;
    for (char *p = q->words; *p;) {
        while (*p && strchr(spaces, *p)) *out++ = *p++;
        if (!*p) break;
        char *end = *p == '"' ? strchr(p + 1, '"') : NULL;
        int literal = end && end > p + 1 && (!end[1] || strchr(spaces, end[1]));
        if (literal) ++p;
        word *w = &q->tokens[q->count++];
        w->text = p;
        size_t bytes = literal ? (size_t)(end - p) : strcspn(p, spaces);
        memcpy(out, p, bytes);
        out += bytes;
        p += bytes;
        if (*p) {
            if (!literal) *out++ = *p;
            *p++ = 0;
        }
        for (const char *s = w->text; *s; s = next(s)) ++w->chars;
        w->fuzzy = !literal && fuzzy && w->chars >= 4;
    }
    *out = 0;
    // A whitespace-only search still finds filenames containing those spaces.
    if (!q->count && *phrase) {
        q->tokens[0].text = phrase;
        q->tokens[0].chars = strlen(phrase);
        q->count = 1;
    }
    q->single_word = q->count == 1 && !strcmp(phrase, q->tokens[0].text);
    // Bound the extra lookup table to 512 bytes per query, even for
    // pasted text. Every candidate has to pass the first word.
    if (q->count && q->tokens[0].fuzzy && q->tokens[0].chars <= 32) {
        const unsigned char *s = (const unsigned char *)q->tokens[0].text;
        size_t n = 0;
        while (s[n] && s[n] < 128) ++n;
        if (!s[n]) {
            q->first_word_masks = calloc(128, sizeof(uint32_t));
            if (q->first_word_masks) {
                for (size_t i = 0; i < n; ++i) q->first_word_masks[s[i]] |= UINT32_C(1) << i;
            }
        }
    }
    if (!make_filter(q)) { jffi_query_free(q); return NULL; }
    return q;
}

void jffi_query_free(jffi_query *q) {
    if (!q) return;
    free(q->phrase);
    free(q->words);
    free(q->filter);
    free(q->first_word_masks);
    free(q);
}

const char *jffi_query_filter(const jffi_query *q) { return q->filter; }
int jffi_query_short(const jffi_query *q) { return q->short_filter; }

static int same_char(const char *a, const char *b) {
    if (*a != *b) return 0;
    size_t n = (size_t)(next(a) - a);
    return n == (size_t)(next(b) - b) && !memcmp(a, b, n);
}

// After the first mismatch the remainder must be exact. Advance by Unicode
// scalar rather than byte, including for a transposition or a missing letter.
static int one_edit(const char *name, const char *term) {
    const char *end = term + strlen(term);
    for (; *name; name = next(name)) {
        const char *a = name, *b = term;
        while (*a && *b && same_char(a, b)) { a = next(a); b = next(b); }
        if (!*b) return 1;
        const char *an = next(a), *bn = next(b);
        if (!*bn) return 1;
        // After the edit, the next byte must agree before it is worth
        // comparing the entire remaining suffix.
        if ((*a == *bn && !strncmp(a, bn, (size_t)(end - bn))) ||
            (*an == *bn && !strncmp(an, bn, (size_t)(end - bn))) ||
            (*an == *b && !strncmp(an, b, (size_t)(end - b)))) return 1;
        if (same_char(an, b) && same_char(a, bn)) {
            const char *tail = next(bn);
            if (!strncmp(next(an), tail, (size_t)(end - tail))) return 1;
        }
    }
    return 0;
}

// Each bit records a matching prefix ending at this character. Track exact
// prefixes, prefixes within one edit and the first half of a transposition.
static int one_edit_short(const jffi_query *q, const char *name) {
    uint32_t exact = 0, edits = 1, swap = 0;
    const uint32_t last = UINT32_C(1) << (q->tokens[0].chars - 1);
    for (const unsigned char *p = (const unsigned char *)name; *p; ++p) {
        if (*p >= 128) return one_edit(name, q->tokens[0].text);
        const uint32_t mask = q->first_word_masks[*p];
        const uint32_t step = (exact << 1) | 1;
        const uint32_t matched = step & mask;
        // Continue a previous edit, substitute, skip an input character,
        // skip a query character or complete the pending swap.
        const uint32_t continued = (edits << 1) & mask;
        edits = continued | step | exact | (matched << 1) | ((swap & mask) << 1);
        if (edits & last) {
            // next() groups stray continuation bytes with the preceding byte.
            if ((p[1] & 0xc0) == 0x80) return one_edit(name, q->tokens[0].text);
            return 1;
        }
        swap = step & (mask >> 1);
        exact = matched;
    }
    return 0;
}

int jffi_rank_folded(const jffi_query *q, const char *name) {
    const char *at = strstr(name, q->phrase);
    if (at) return at == name ? (strcmp(name, q->phrase) == 0 ? 0 : 1) : 2;
    int rank = 3;
    for (size_t i = 0; i < q->count; ++i) {
        const word *w = &q->tokens[i];
        if (!q->single_word && strstr(name, w->text)) continue;
        if (!w->fuzzy) return -1;
        int match = i == 0 && q->first_word_masks ? one_edit_short(q, name) : one_edit(name, w->text);
        if (!match) return -1;
        rank = 4;
    }
    return rank;
}

int jffi_name_rank(const jffi_query *q, const char *name, size_t length) {
    char scratch[512];
    char *key = jffi_fold_buffer(name, length, scratch, sizeof(scratch));
    if (!key) return -2;
    int rank = jffi_rank_folded(q, key);
    if (key != scratch) free(key);
    return rank;
}
