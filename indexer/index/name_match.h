#pragma once
#include <stddef.h>

// The engine and the live folder view share this matcher. Inputs are UTF-8.
// The query owns the folded search text and its optional FTS5 candidate filter.
typedef struct jffi_query jffi_query;
jffi_query *jffi_query_new(const char *text, size_t length, int fuzzy);
void jffi_query_free(jffi_query *query);
int jffi_name_rank(const jffi_query *query, const char *name, size_t length);
// For callers already holding a NUL-terminated key from jffi_fold_buffer.
int jffi_rank_folded(const jffi_query *query, const char *key);
const char *jffi_query_filter(const jffi_query *query);
int jffi_query_short(const jffi_query *query);

// Returns a newly allocated string. The stored filename is never modified.
char *jffi_fold(const char *text, size_t length);

// Free the result only when it differs from the caller's scratch buffer.
char *jffi_fold_buffer(const char *text, size_t length, char *scratch, size_t capacity);
