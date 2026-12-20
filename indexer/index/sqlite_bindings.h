#include <sqlite3.h>

int jffi_bind_blob(sqlite3_stmt *statement, int position, const void *value, sqlite3_uint64 length);
int jffi_bind_text(sqlite3_stmt *statement, int position, const char *value, sqlite3_uint64 length);
int jffi_register_short_filename_tokenizer(sqlite3 *db);
int jffi_batch_filename_inserts(sqlite3 *db, int enabled);
#include "name_match.h"

int jffi_register_matcher(sqlite3 *db);
int jffi_bind_query(sqlite3_stmt *statement, int position, jffi_query *query);
