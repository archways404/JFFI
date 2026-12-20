#include "sqlite_bindings.h"
#include <stddef.h>
#include <string.h>

// Omit just the two per-row search inserts on the initial scan connection.
// Direct batch writes and other triggers (including cascades) must still run.
static int batch_filename_inserts(void *context, int action, const char *table,
                                  const char *column, const char *schema, const char *trigger) {
    (void)context;
    (void)column;
    if (action == SQLITE_INSERT && trigger && schema && !strcmp(schema, "main") &&
        ((!strcmp(trigger, "filename_search_insert") && !strcmp(table, "filename_search")) ||
         (!strcmp(trigger, "short_filename_search_insert") && !strcmp(table, "short_filename_search"))))
        return SQLITE_IGNORE;
    return SQLITE_OK;
}

int jffi_batch_filename_inserts(sqlite3 *db, int enabled) {
    return sqlite3_set_authorizer(db, enabled ? batch_filename_inserts : NULL, NULL);
}

/* SQLite's special destructor sentinel is expressed as a C function-pointer cast. */
int jffi_bind_blob(sqlite3_stmt *statement, int position, const void *value, sqlite3_uint64 length) {
    return sqlite3_bind_blob64(statement, position, value, length, SQLITE_TRANSIENT);
}

int jffi_bind_text(sqlite3_stmt *statement, int position, const char *value, sqlite3_uint64 length) {
    return sqlite3_bind_text64(statement, position, value, length, SQLITE_TRANSIENT, SQLITE_UTF8);
}

static int next_character(const char *text, int length, int start) {
    unsigned char lead = (unsigned char)text[start];
    int width = lead < 0xc0 ? 1 : lead < 0xe0 ? 2 : lead < 0xf0 ? 3 : lead < 0xf5 ? 4 : 1;
    int end = start + 1;
    while (end < length && end - start < width && ((unsigned char)text[end] & 0xc0) == 0x80) {
        ++end;
    }
    return end;
}

static int short_filename_create(void *context, const char **args, int count, Fts5Tokenizer **tokenizer) {
    (void)args;
    if (count != 0) return SQLITE_ERROR;
    *tokenizer = context;
    return SQLITE_OK;
}

static void short_filename_delete(Fts5Tokenizer *tokenizer) {
    (void)tokenizer;
}

static int short_filename_tokenize(
    Fts5Tokenizer *tokenizer, void *context, int flags, const char *text, int length,
    const char *locale, int locale_length,
    int (*token)(void *, int, const char *, int, int, int)
) {
    (void)tokenizer;
    (void)locale;
    (void)locale_length;
    // Search passes a whole term of one or two characters. Document tokens
    // cover every overlapping pair and each individual character.
    if (flags & FTS5_TOKENIZE_QUERY) {
        return length == 0 ? SQLITE_OK : token(context, 0, text, length, 0, length);
    }
    int previous = 0;
    for (int start = 0; start < length;) {
        int end = next_character(text, length, start);
        int rc = token(context, 0, text + start, end - start, start, end);
        if (rc != SQLITE_OK) return rc;
        if (start > 0) {
            rc = token(context, 0, text + previous, end - previous, previous, end);
            if (rc != SQLITE_OK) return rc;
        }
        previous = start;
        start = end;
    }
    return SQLITE_OK;
}

#ifdef _WIN32
// FTS5 maintains this total in the same transaction as the filename rows.
static void filename_rows(const Fts5ExtensionApi *api, Fts5Context *fts,
                          sqlite3_context *context, int argc, sqlite3_value **args) {
    (void)argc;
    (void)args;
    sqlite3_int64 rows;
    int rc = api->xRowCount(fts, &rows);
    if (rc == SQLITE_OK) sqlite3_result_int64(context, rows);
    else sqlite3_result_error_code(context, rc);
}
#endif

int jffi_register_short_filename_tokenizer(sqlite3 *db) {
    fts5_api *api = NULL;
    sqlite3_stmt *statement = NULL;
    int rc = sqlite3_prepare_v2(db, "SELECT fts5(?1)", -1, &statement, NULL);
    if (rc == SQLITE_OK) rc = sqlite3_bind_pointer(statement, 1, &api, "fts5_api_ptr", NULL);
    if (rc == SQLITE_OK) {
        rc = sqlite3_step(statement);
        if (rc == SQLITE_ROW) rc = SQLITE_OK;
    }
    sqlite3_finalize(statement);
    if (rc != SQLITE_OK) return rc;
    if (api == NULL || api->iVersion < 3) return SQLITE_ERROR;

#ifdef _WIN32
    rc = api->xCreateFunction(api, "jffi_filename_rows", NULL, filename_rows, NULL);
    if (rc != SQLITE_OK) return rc;
#endif
    fts5_tokenizer_v2 tokenizer = {2, short_filename_create, short_filename_delete, short_filename_tokenize};
    // Schema 9 stores this tokenizer name in the FTS table definition.
    return api->xCreateTokenizer_v2(api, "phlr_short_filename", db, &tokenizer, NULL);
}

#include <stdlib.h>

static void folded(sqlite3_context *context, int argc, sqlite3_value **args) {
    (void)argc;
    const char *name = sqlite3_value_blob(args[0]);
    size_t length = (size_t)sqlite3_value_bytes(args[0]);
    char scratch[512];
    char *result = jffi_fold_buffer(name, length, scratch, sizeof(scratch));
    if (!result) sqlite3_result_error_nomem(context);
    else if (result == scratch) sqlite3_result_text(context, result, -1, SQLITE_TRANSIENT);
    else sqlite3_result_text(context, result, -1, free);
}

static void name_rank(sqlite3_context *context, int argc, sqlite3_value **args) {
    (void)argc;
    const jffi_query *query = sqlite3_value_pointer(args[0], "jffi.query");
    if (!query) { sqlite3_result_error(context, "Missing filename query", -1); return; }
    const char *name = sqlite3_value_blob(args[1]);
    int rank = jffi_name_rank(query, name, (size_t)sqlite3_value_bytes(args[1]));
    if (rank == -2) sqlite3_result_error_nomem(context);
    else sqlite3_result_int(context, rank);
}

int jffi_register_matcher(sqlite3 *db) {
    int flags = SQLITE_UTF8 | SQLITE_DETERMINISTIC;
    // Schema 13 indexes and triggers persist this SQL name across app renames.
    int rc = sqlite3_create_function(db, "phlr_fold", 1, flags | SQLITE_INNOCUOUS, NULL, folded, NULL, NULL);
    if (rc != SQLITE_OK) return rc;
    return sqlite3_create_function(db, "jffi_rank", 2, flags | SQLITE_DIRECTONLY, NULL, name_rank, NULL, NULL);
}

int jffi_bind_query(sqlite3_stmt *statement, int position, jffi_query *query) {
    return sqlite3_bind_pointer(statement, position, query, "jffi.query", NULL);
}
