#ifndef JCORE_H
#define JCORE_H
#ifdef __cplusplus
extern "C" {
#endif

/* All handles require a stable process cwd and credentials throughout a call.
 * The host approves every read. A null return indicates a failed operation.
 * Call exactly one thread at a time per handle. Share an idle handle only
 * within the same approved project, permissions and sandbox. */
void *jcore_open_v1(void);
void *jcore_share_v1(const void *handle);
/* UTF-8 JSON request and response. No Git, stdin data or subprocess fallback. */
char *jcore_read_v1(void *handle, const char *request);
void jcore_free_v1(char *response);
void jcore_close_v1(void *handle);

#ifdef __cplusplus
}
#endif
#endif
