/* SPDX-License-Identifier: GPL-3.0-or-later
 *
 * Small C API over libfreerdp used by the embedded GTK session view.
 * Everything that touches FreeRDP structs lives on the C side, so the Rust
 * code never depends on FreeRDP's struct layouts.
 *
 * Threading: callbacks run on the RDP thread. Input / clipboard / resize
 * calls may come from any thread (they are queued).
 */
#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct CapSession CapSession;

enum CapDisconnectKind {
	CAP_DISCONNECT_NORMAL = 0,
	CAP_DISCONNECT_AUTH = 1,
	CAP_DISCONNECT_ERROR = 2,
};

enum CapClipKind {
	CAP_CLIP_TEXT = 1,  /* UTF-8 text */
	CAP_CLIP_IMAGE = 2, /* PNG */
	CAP_CLIP_FILES = 3, /* text/uri-list */
};

typedef struct {
	void* user;

	void (*connected)(void* user, uint32_t width, uint32_t height);
	/* Damage: area of the frame buffer that changed. */
	void (*frame)(void* user, int32_t x, int32_t y, int32_t w, int32_t h);
	/* The remote desktop size changed. */
	void (*resized)(void* user, uint32_t width, uint32_t height);
	/* Cursor: bgra==NULL hides it. Data is only valid during the call. */
	void (*pointer)(void* user, const uint8_t* bgra, uint32_t w, uint32_t h, uint32_t hx,
	                uint32_t hy);
	void (*pointer_default)(void* user);

	/* Blocking: return 1 = trust always, 2 = this time, 0 = reject. */
	int (*certificate)(void* user, const char* host, uint16_t port, const char* common_name,
	                   const char* subject, const char* issuer, const char* fingerprint,
	                   int changed);
	/* Blocking: fill new malloc()ed strings and return 1, or 0 to cancel. */
	int (*authenticate)(void* user, int gateway, char** username, char** domain, char** password);
	/* Blocking: return 1 to accept. */
	int (*consent)(void* user, const char* message);

	/* Clipboard */
	void (*clip_remote_formats)(void* user, int has_text, int has_image);
	void (*clip_remote_data)(void* user, int kind, const uint8_t* data, size_t len);
	/* The server wants our clipboard: answer with cap_clip_provide(kind, ...). */
	void (*clip_local_request)(void* user, int kind);

	/* Called once, at the very end. name / message may be NULL. */
	void (*disconnected)(void* user, int kind, uint32_t code, const char* name,
	                     const char* message);
} CapCallbacks;

/* Parse FreeRDP command line arguments (argv[0] is ignored).
 * Returns NULL and an error message (static string) on failure. */
CapSession* cap_session_new(int argc, char** argv, const CapCallbacks* cb, const char** error);
int cap_session_start(CapSession* s);
/* Ask the session to end; `disconnected` will be called. */
void cap_session_stop(CapSession* s);
/* Joins the RDP thread. Only call after `disconnected` (or if never started). */
void cap_session_free(CapSession* s);

/* Frame buffer access (BGRX32). Hold the lock only while copying. */
const uint8_t* cap_frame_lock(CapSession* s, uint32_t* width, uint32_t* height, uint32_t* stride);
void cap_frame_unlock(CapSession* s);

/* Input. `evdev` is a Linux evdev key code (GDK hardware keycode - 8). */
void cap_send_key(CapSession* s, int down, uint32_t evdev);
void cap_send_mouse_move(CapSession* s, int32_t x, int32_t y);
/* button: 1 left, 2 middle, 3 right, 8 back, 9 forward */
void cap_send_mouse_button(CapSession* s, int button, int down, int32_t x, int32_t y);
/* delta in wheel units (120 = one notch), positive = up / right */
void cap_send_wheel(CapSession* s, int horizontal, int32_t delta, int32_t x, int32_t y);
/* flags: 1 scroll, 2 num, 4 caps */
void cap_send_focus_in(CapSession* s, uint32_t lock_flags);
void cap_send_ctrl_alt_del(CapSession* s);
/* Dynamic resolution (pixels) and scale (percent, 100..500). */
void cap_request_resize(CapSession* s, uint32_t width, uint32_t height, uint32_t scale);
/* Stop / resume graphics updates while the view is hidden. */
void cap_suppress_output(CapSession* s, int suppress);

/* Clipboard */
void cap_clip_announce(CapSession* s, int has_text, int has_image, int has_files);
void cap_clip_request(CapSession* s, int kind);
/* data may be NULL to fail the request */
void cap_clip_provide(CapSession* s, int kind, const uint8_t* data, size_t len);

#ifdef __cplusplus
}
#endif
