/* SPDX-License-Identifier: GPL-3.0-or-later
 *
 * Embedded FreeRDP session: GDI rendering (with the RDPGFX/H.264 pipeline),
 * pointer, input queue, display control and clipboard.
 */
#include "capi.h"

#include <pthread.h>
#include <stdlib.h>
#include <string.h>

#include <freerdp/freerdp.h>
#include <freerdp/client.h>
#include <freerdp/client/cmdline.h>
#include <freerdp/client/channels.h>
#include <freerdp/client/cliprdr.h>
#include <freerdp/client/client_cliprdr_file.h>
#include <freerdp/client/disp.h>
#include <freerdp/channels/channels.h>
#include <freerdp/event.h>
#include <freerdp/error.h>
#include <freerdp/gdi/gdi.h>
#include <freerdp/gdi/gfx.h>
#include <freerdp/graphics.h>
#include <freerdp/input.h>
#include <freerdp/utils/cliprdr_utils.h>
#include <winpr/clipboard.h>
#include <winpr/string.h>
#include <winpr/synch.h>

#define TAG "capivardp"
#define FILE_FORMAT_NAME "FileGroupDescriptorW"

/* ------------------------------------------------------------------ */
/* Input queue                                                         */

enum EvType { EV_KEY, EV_MOUSE, EV_EXTMOUSE, EV_FOCUS, EV_RESIZE, EV_SUPPRESS, EV_PAUSE };

typedef struct {
	int type;
	uint32_t a, b, c, d;
} Ev;

struct CapSession {
	freerdp* instance;
	rdpContext* context;
	CapCallbacks cb;

	pthread_t thread;
	int thread_started;
	volatile int stop_requested;

	pthread_mutex_t queue_lock;
	HANDLE wake;
	Ev* queue;
	size_t queue_len, queue_cap;

	/* display control */
	DispClientContext* disp;
	int disp_ready;
	uint32_t pending_w, pending_h, pending_scale;

	/* clipboard */
	pthread_mutex_t clip_lock;
	CliprdrClientContext* clip;
	CliprdrFileContext* file;
	wClipboard* system;
	int clip_synced;
	int announce_text, announce_image, announce_files, announce_pending;
	uint32_t remote_text_id, remote_image_id;
	int request_kind;           /* what we asked the server for */
	uint32_t local_req_format;  /* what the server asked us for */
};

typedef struct {
	rdpClientContext common;
	CapSession* s;
} CapContext;

static CapSession* S(rdpContext* ctx)
{
	return ((CapContext*)ctx)->s;
}

static void queue_push(CapSession* s, int type, uint32_t a, uint32_t b, uint32_t c, uint32_t d)
{
	pthread_mutex_lock(&s->queue_lock);
	if (s->queue_len == s->queue_cap) {
		size_t cap = s->queue_cap ? s->queue_cap * 2 : 64;
		Ev* q = realloc(s->queue, cap * sizeof(Ev));
		if (!q) {
			pthread_mutex_unlock(&s->queue_lock);
			return;
		}
		s->queue = q;
		s->queue_cap = cap;
	}
	/* Coalesce consecutive mouse moves. */
	if (type == EV_MOUSE && a == PTR_FLAGS_MOVE && s->queue_len > 0) {
		Ev* last = &s->queue[s->queue_len - 1];
		if (last->type == EV_MOUSE && last->a == PTR_FLAGS_MOVE) {
			last->b = b;
			last->c = c;
			pthread_mutex_unlock(&s->queue_lock);
			SetEvent(s->wake);
			return;
		}
	}
	s->queue[s->queue_len++] = (Ev){ type, a, b, c, d };
	pthread_mutex_unlock(&s->queue_lock);
	SetEvent(s->wake);
}

static void send_layout(CapSession* s, uint32_t w, uint32_t h, uint32_t scale)
{
	if (!s->disp || !s->disp_ready || w < 200 || h < 200)
		return;
	w &= ~1u; /* width must be even */
	if (w > 8192)
		w = 8192;
	if (h > 8192)
		h = 8192;
	if (scale < 100)
		scale = 100;
	if (scale > 500)
		scale = 500;

	DISPLAY_CONTROL_MONITOR_LAYOUT layout = { 0 };
	layout.Flags = DISPLAY_CONTROL_MONITOR_PRIMARY;
	layout.Left = 0;
	layout.Top = 0;
	layout.Width = w;
	layout.Height = h;
	layout.Orientation = ORIENTATION_LANDSCAPE;
	layout.PhysicalWidth = 0;
	layout.PhysicalHeight = 0;
	layout.DesktopScaleFactor = scale;
	layout.DeviceScaleFactor = scale >= 175 ? 180 : (scale >= 125 ? 140 : 100);
	(void)s->disp->SendMonitorLayout(s->disp, 1, &layout);
}

static void drain_queue(CapSession* s)
{
	rdpInput* input = s->context->input;
	for (;;) {
		Ev ev;
		pthread_mutex_lock(&s->queue_lock);
		if (s->queue_len == 0) {
			ResetEvent(s->wake);
			pthread_mutex_unlock(&s->queue_lock);
			return;
		}
		ev = s->queue[0];
		memmove(s->queue, s->queue + 1, (s->queue_len - 1) * sizeof(Ev));
		s->queue_len--;
		pthread_mutex_unlock(&s->queue_lock);

		switch (ev.type) {
			case EV_KEY:
				(void)freerdp_input_send_keyboard_event_ex(input, ev.a != 0, FALSE, ev.b);
				break;
			case EV_PAUSE:
				(void)freerdp_input_send_keyboard_pause_event(input);
				break;
			case EV_MOUSE:
				(void)freerdp_input_send_mouse_event(input, (UINT16)ev.a, (UINT16)ev.b,
				                                     (UINT16)ev.c);
				break;
			case EV_EXTMOUSE:
				(void)freerdp_input_send_extended_mouse_event(input, (UINT16)ev.a, (UINT16)ev.b,
				                                              (UINT16)ev.c);
				break;
			case EV_FOCUS:
				(void)freerdp_input_send_focus_in_event(input, (UINT16)ev.a);
				(void)freerdp_input_send_synchronize_event(input, ev.a);
				break;
			case EV_RESIZE:
				s->pending_w = ev.a;
				s->pending_h = ev.b;
				s->pending_scale = ev.c;
				send_layout(s, ev.a, ev.b, ev.c);
				break;
			case EV_SUPPRESS:
				if (s->context->gdi) {
					rdpGdi* gdi = s->context->gdi;
					(void)gdi_send_suppress_output(gdi, ev.a != 0);
					if (ev.a == 0 && s->context->update && s->context->update->RefreshRect) {
						/* Ask for a full repaint so the view is current right away. */
						const RECTANGLE_16 r = { 0, 0, (UINT16)gdi->width, (UINT16)gdi->height };
						(void)s->context->update->RefreshRect(s->context, 1, &r);
					}
				}
				break;
			default:
				break;
		}
	}
}

/* ------------------------------------------------------------------ */
/* evdev -> RDP scancode                                               */

static uint32_t evdev_to_rdp(uint32_t k)
{
	/* Keys 1..88 (Esc..F12) match PC/AT set 1 directly. */
	if (k >= 1 && k <= 88)
		return k;
	switch (k) {
		case 89: return 0x73;           /* KEY_RO (ABNT2 /?) */
		case 92: return 0x79;           /* HENKAN */
		case 93: return 0x70;           /* KATAKANAHIRAGANA */
		case 94: return 0x7B;           /* MUHENKAN */
		case 95: return 0x5C;           /* KPJPCOMMA */
		case 96: return 0x11C;          /* KPENTER */
		case 97: return 0x11D;          /* RIGHTCTRL */
		case 98: return 0x135;          /* KPSLASH */
		case 99: return 0x137;          /* SYSRQ / Print */
		case 100: return 0x138;         /* RIGHTALT / AltGr */
		case 102: return 0x147;         /* HOME */
		case 103: return 0x148;         /* UP */
		case 104: return 0x149;         /* PAGEUP */
		case 105: return 0x14B;         /* LEFT */
		case 106: return 0x14D;         /* RIGHT */
		case 107: return 0x14F;         /* END */
		case 108: return 0x150;         /* DOWN */
		case 109: return 0x151;         /* PAGEDOWN */
		case 110: return 0x152;         /* INSERT */
		case 111: return 0x153;         /* DELETE */
		case 113: return 0x120;         /* MUTE */
		case 114: return 0x12E;         /* VOLUMEDOWN */
		case 115: return 0x130;         /* VOLUMEUP */
		case 117: return 0x59;          /* KPEQUAL */
		case 121: return 0x7E;          /* KPCOMMA (ABNT2 keypad .) */
		case 122: return 0x72;          /* HANGEUL */
		case 123: return 0x71;          /* HANJA */
		case 124: return 0x7D;          /* YEN */
		case 125: return 0x15B;         /* LEFTMETA */
		case 126: return 0x15C;         /* RIGHTMETA */
		case 127: return 0x15D;         /* COMPOSE / Menu */
		case 140: return 0x121;         /* CALC */
		case 155: return 0x16C;         /* MAIL */
		case 158: return 0x16A;         /* BACK */
		case 159: return 0x169;         /* FORWARD */
		case 163: return 0x119;         /* NEXTSONG */
		case 164: return 0x122;         /* PLAYPAUSE */
		case 165: return 0x110;         /* PREVIOUSSONG */
		case 166: return 0x124;         /* STOPCD */
		case 172: return 0x132;         /* HOMEPAGE */
		case 183: return 0x64;          /* F13 */
		case 184: return 0x65;          /* F14 */
		case 185: return 0x66;          /* F15 */
		case 186: return 0x67;          /* F16 */
		case 187: return 0x68;          /* F17 */
		case 188: return 0x69;          /* F18 */
		case 189: return 0x6A;          /* F19 */
		case 190: return 0x6B;          /* F20 */
		case 191: return 0x6C;          /* F21 */
		case 192: return 0x6D;          /* F22 */
		case 193: return 0x6E;          /* F23 */
		case 194: return 0x76;          /* F24 */
		case 217: return 0x165;         /* SEARCH */
		default: return 0;
	}
}

/* ------------------------------------------------------------------ */
/* Pointer                                                             */

typedef struct {
	rdpPointer pointer;
	BYTE* data;
} CapPointer;

static BOOL cap_pointer_new(rdpContext* context, rdpPointer* pointer)
{
	CapPointer* p = (CapPointer*)pointer;
	const size_t size = 4ull * pointer->width * pointer->height;
	free(p->data);
	p->data = NULL;
	if (size == 0)
		return TRUE;
	p->data = calloc(1, size);
	if (!p->data)
		return FALSE;
	return freerdp_image_copy_from_pointer_data(
	    p->data, PIXEL_FORMAT_BGRA32, 0, 0, 0, pointer->width, pointer->height,
	    pointer->xorMaskData, pointer->lengthXorMask, pointer->andMaskData, pointer->lengthAndMask,
	    pointer->xorBpp, &context->gdi->palette);
}

static void cap_pointer_free(rdpContext* context, rdpPointer* pointer)
{
	(void)context;
	CapPointer* p = (CapPointer*)pointer;
	free(p->data);
	p->data = NULL;
}

static BOOL cap_pointer_set(rdpContext* context, rdpPointer* pointer)
{
	CapSession* s = S(context);
	CapPointer* p = (CapPointer*)pointer;
	if (s->cb.pointer && p->data)
		s->cb.pointer(s->cb.user, p->data, pointer->width, pointer->height, pointer->xPos,
		              pointer->yPos);
	return TRUE;
}

static BOOL cap_pointer_set_null(rdpContext* context)
{
	CapSession* s = S(context);
	if (s->cb.pointer)
		s->cb.pointer(s->cb.user, NULL, 0, 0, 0, 0);
	return TRUE;
}

static BOOL cap_pointer_set_default(rdpContext* context)
{
	CapSession* s = S(context);
	if (s->cb.pointer_default)
		s->cb.pointer_default(s->cb.user);
	return TRUE;
}

static BOOL cap_pointer_set_position(rdpContext* context, UINT32 x, UINT32 y)
{
	(void)context;
	(void)x;
	(void)y;
	return TRUE;
}

/* ------------------------------------------------------------------ */
/* Painting                                                            */

/* update_begin_paint() already takes the (recursive) update lock and resets
 * the invalid region; the frame buffer is only read under that same lock. */
static BOOL cap_begin_paint(rdpContext* context)
{
	(void)context;
	return TRUE;
}

static BOOL cap_end_paint(rdpContext* context)
{
	CapSession* s = S(context);
	rdpGdi* gdi = context->gdi;
	int32_t x1 = INT32_MAX, y1 = INT32_MAX, x2 = INT32_MIN, y2 = INT32_MIN;
	int any = 0;

	if (gdi && gdi->primary && gdi->primary->hdc && gdi->primary->hdc->hwnd) {
		HGDI_WND hwnd = gdi->primary->hdc->hwnd;
		if (!hwnd->invalid->null && !gdi->suppressOutput) {
			for (INT32 i = 0; i < hwnd->ninvalid; i++) {
				const GDI_RGN* r = &hwnd->cinvalid[i];
				if (r->w <= 0 || r->h <= 0)
					continue;
				if (r->x < x1) x1 = r->x;
				if (r->y < y1) y1 = r->y;
				if (r->x + r->w > x2) x2 = r->x + r->w;
				if (r->y + r->h > y2) y2 = r->y + r->h;
				any = 1;
			}
		}
	}

	if (any && s->cb.frame)
		s->cb.frame(s->cb.user, x1, y1, x2 - x1, y2 - y1);
	return TRUE;
}

static BOOL cap_desktop_resize(rdpContext* context)
{
	CapSession* s = S(context);
	rdpSettings* settings = context->settings;
	const UINT32 w = freerdp_settings_get_uint32(settings, FreeRDP_DesktopWidth);
	const UINT32 h = freerdp_settings_get_uint32(settings, FreeRDP_DesktopHeight);
	const BOOL rc = gdi_resize(context->gdi, w, h);
	if (rc && s->cb.resized)
		s->cb.resized(s->cb.user, w, h);
	return rc;
}

static BOOL cap_play_sound(rdpContext* context, const PLAY_SOUND_UPDATE* play_sound)
{
	(void)context;
	(void)play_sound;
	return TRUE;
}

static BOOL cap_keyboard_indicators(rdpContext* context, UINT16 led_flags)
{
	(void)context;
	(void)led_flags;
	return TRUE;
}

static BOOL cap_keyboard_ime(rdpContext* context, UINT16 imeId, UINT32 imeState, UINT32 imeConvMode)
{
	(void)context;
	(void)imeId;
	(void)imeState;
	(void)imeConvMode;
	return TRUE;
}

/* ------------------------------------------------------------------ */
/* Clipboard                                                           */

static CapSession* clip_session(CliprdrClientContext* clip)
{
	return (CapSession*)cliprdr_file_context_get_context((CliprdrFileContext*)clip->custom);
}

static UINT clip_send_format_list(CapSession* s)
{
	CLIPRDR_FORMAT formats[3] = { 0 };
	UINT32 n = 0;
	if (s->announce_text)
		formats[n++] = (CLIPRDR_FORMAT){ CF_UNICODETEXT, NULL };
	if (s->announce_image)
		formats[n++] = (CLIPRDR_FORMAT){ CF_DIB, NULL };
	if (s->announce_files)
		formats[n++] = (CLIPRDR_FORMAT){ ClipboardRegisterFormat(s->system, FILE_FORMAT_NAME),
			                             (char*)FILE_FORMAT_NAME };
	const CLIPRDR_FORMAT_LIST list = { { CB_FORMAT_LIST, 0, 0 }, n, formats };
	(void)cliprdr_file_context_notify_new_client_format_list(s->file);
	return s->clip->ClientFormatList(s->clip, &list);
}

static UINT clip_monitor_ready(CliprdrClientContext* clip, const CLIPRDR_MONITOR_READY* ready)
{
	(void)ready;
	CapSession* s = clip_session(clip);
	CLIPRDR_GENERAL_CAPABILITY_SET general = { CB_CAPSTYPE_GENERAL, 12, CB_CAPS_VERSION_2,
		                                       CB_USE_LONG_FORMAT_NAMES |
		                                           cliprdr_file_context_current_flags(s->file) };
	const CLIPRDR_CAPABILITIES caps = { { CB_TYPE_NONE, 0, 0 },
		                                1,
		                                (CLIPRDR_CAPABILITY_SET*)&general };
	UINT rc = clip->ClientCapabilities(clip, &caps);
	if (rc != CHANNEL_RC_OK)
		return rc;

	pthread_mutex_lock(&s->clip_lock);
	s->clip_synced = 1;
	rc = clip_send_format_list(s);
	s->announce_pending = 0;
	pthread_mutex_unlock(&s->clip_lock);
	return rc;
}

static UINT clip_server_caps(CliprdrClientContext* clip, const CLIPRDR_CAPABILITIES* caps)
{
	CapSession* s = clip_session(clip);
	const BYTE* ptr = (const BYTE*)caps->capabilitySets;
	(void)cliprdr_file_context_remote_set_flags(s->file, 0);
	for (UINT32 i = 0; i < caps->cCapabilitiesSets; i++) {
		const CLIPRDR_CAPABILITY_SET* set = (const CLIPRDR_CAPABILITY_SET*)ptr;
		if (set->capabilitySetType == CB_CAPSTYPE_GENERAL) {
			const CLIPRDR_GENERAL_CAPABILITY_SET* g = (const CLIPRDR_GENERAL_CAPABILITY_SET*)set;
			(void)cliprdr_file_context_remote_set_flags(s->file, g->generalFlags);
		}
		ptr += set->capabilitySetLength;
	}
	return CHANNEL_RC_OK;
}

static UINT clip_server_format_list(CliprdrClientContext* clip, const CLIPRDR_FORMAT_LIST* list)
{
	CapSession* s = clip_session(clip);
	int has_text = 0, has_image = 0;
	uint32_t text_id = 0, image_id = 0;

	for (UINT32 i = 0; i < list->numFormats; i++) {
		const CLIPRDR_FORMAT* f = &list->formats[i];
		switch (f->formatId) {
			case CF_UNICODETEXT:
				has_text = 1;
				text_id = CF_UNICODETEXT;
				break;
			case CF_TEXT:
				if (!text_id) {
					has_text = 1;
					text_id = CF_TEXT;
				}
				break;
			case CF_DIB:
				has_image = 1;
				image_id = CF_DIB;
				break;
			case CF_DIBV5:
				if (!image_id) {
					has_image = 1;
					image_id = CF_DIBV5;
				}
				break;
			default:
				break;
		}
	}
	pthread_mutex_lock(&s->clip_lock);
	s->remote_text_id = text_id;
	s->remote_image_id = image_id;
	pthread_mutex_unlock(&s->clip_lock);

	const CLIPRDR_FORMAT_LIST_RESPONSE resp = { { CB_FORMAT_LIST_RESPONSE, CB_RESPONSE_OK, 0 } };
	UINT rc = clip->ClientFormatListResponse(clip, &resp);

	if (s->cb.clip_remote_formats)
		s->cb.clip_remote_formats(s->cb.user, has_text, has_image);
	return rc;
}

static UINT clip_server_format_list_response(CliprdrClientContext* clip,
                                             const CLIPRDR_FORMAT_LIST_RESPONSE* resp)
{
	(void)clip;
	(void)resp;
	return CHANNEL_RC_OK;
}

static UINT clip_send_data_response(CapSession* s, const BYTE* data, UINT32 len)
{
	CLIPRDR_FORMAT_DATA_RESPONSE resp = { 0 };
	resp.common.msgType = CB_FORMAT_DATA_RESPONSE;
	resp.common.msgFlags = data ? CB_RESPONSE_OK : CB_RESPONSE_FAIL;
	resp.common.dataLen = data ? len : 0;
	resp.requestedFormatData = data;
	return s->clip->ClientFormatDataResponse(s->clip, &resp);
}

static UINT clip_server_data_request(CliprdrClientContext* clip,
                                     const CLIPRDR_FORMAT_DATA_REQUEST* req)
{
	CapSession* s = clip_session(clip);
	const uint32_t id = req->requestedFormatId;
	int kind = 0;

	pthread_mutex_lock(&s->clip_lock);
	const uint32_t file_id = ClipboardRegisterFormat(s->system, FILE_FORMAT_NAME);
	if (id == CF_UNICODETEXT || id == CF_TEXT || id == CF_OEMTEXT)
		kind = CAP_CLIP_TEXT;
	else if (id == CF_DIB || id == CF_DIBV5)
		kind = CAP_CLIP_IMAGE;
	else if (id == file_id)
		kind = CAP_CLIP_FILES;
	s->local_req_format = id;
	pthread_mutex_unlock(&s->clip_lock);

	if (!kind || !s->cb.clip_local_request)
		return clip_send_data_response(s, NULL, 0);
	s->cb.clip_local_request(s->cb.user, kind);
	return CHANNEL_RC_OK;
}

static UINT clip_server_data_response(CliprdrClientContext* clip,
                                      const CLIPRDR_FORMAT_DATA_RESPONSE* resp)
{
	CapSession* s = clip_session(clip);
	const BYTE* data = resp->requestedFormatData;
	const UINT32 len = resp->common.dataLen;
	const int ok = (resp->common.msgFlags & CB_RESPONSE_OK) && data && len > 0;

	pthread_mutex_lock(&s->clip_lock);
	const int kind = s->request_kind;
	const uint32_t text_id = s->remote_text_id;
	const uint32_t image_id = s->remote_image_id;
	s->request_kind = 0;

	uint8_t* out = NULL;
	size_t out_len = 0;
	if (ok && kind == CAP_CLIP_TEXT) {
		if (text_id == CF_UNICODETEXT) {
			out = (uint8_t*)ConvertWCharNToUtf8Alloc((const WCHAR*)data, len / sizeof(WCHAR),
			                                         &out_len);
		} else {
			out = calloc(1, len + 1);
			if (out) {
				memcpy(out, data, len);
				out_len = strnlen((char*)out, len);
			}
		}
		/* strip trailing NULs */
		while (out && out_len > 0 && out[out_len - 1] == '\0')
			out_len--;
	} else if (ok && kind == CAP_CLIP_IMAGE) {
		UINT32 size = 0;
		if (ClipboardSetData(s->system, image_id, data, len)) {
			const UINT32 png = ClipboardGetFormatId(s->system, "image/png");
			if (png)
				out = ClipboardGetData(s->system, png, &size);
			if (!out) {
				const UINT32 bmp = ClipboardGetFormatId(s->system, "image/bmp");
				if (bmp)
					out = ClipboardGetData(s->system, bmp, &size);
			}
		}
		ClipboardEmpty(s->system);
		out_len = size;
	}
	pthread_mutex_unlock(&s->clip_lock);

	if (out && out_len > 0 && s->cb.clip_remote_data)
		s->cb.clip_remote_data(s->cb.user, kind, out, out_len);
	free(out);
	return CHANNEL_RC_OK;
}

void cap_clip_announce(CapSession* s, int has_text, int has_image, int has_files)
{
	pthread_mutex_lock(&s->clip_lock);
	s->announce_text = has_text;
	s->announce_image = has_image;
	s->announce_files = has_files;
	if (s->clip && s->clip_synced)
		(void)clip_send_format_list(s);
	else
		s->announce_pending = 1;
	pthread_mutex_unlock(&s->clip_lock);
}

void cap_clip_request(CapSession* s, int kind)
{
	pthread_mutex_lock(&s->clip_lock);
	uint32_t id = 0;
	if (kind == CAP_CLIP_TEXT)
		id = s->remote_text_id;
	else if (kind == CAP_CLIP_IMAGE)
		id = s->remote_image_id;
	if (s->clip && id) {
		s->request_kind = kind;
		CLIPRDR_FORMAT_DATA_REQUEST req = { 0 };
		req.common.msgType = CB_FORMAT_DATA_REQUEST;
		req.requestedFormatId = id;
		(void)s->clip->ClientFormatDataRequest(s->clip, &req);
	}
	pthread_mutex_unlock(&s->clip_lock);
}

void cap_clip_provide(CapSession* s, int kind, const uint8_t* data, size_t len)
{
	pthread_mutex_lock(&s->clip_lock);
	if (!s->clip) {
		pthread_mutex_unlock(&s->clip_lock);
		return;
	}
	const uint32_t req = s->local_req_format;
	BYTE* out = NULL;
	UINT32 out_len = 0;

	if (data && len > 0 && kind == CAP_CLIP_TEXT) {
		if (req == CF_UNICODETEXT) {
			size_t wlen = 0;
			WCHAR* w = ConvertUtf8NToWCharAlloc((const char*)data, len, &wlen);
			if (w) {
				out = (BYTE*)w;
				out_len = (UINT32)((wlen + 1) * sizeof(WCHAR));
			}
		} else {
			out = calloc(1, len + 1);
			if (out) {
				memcpy(out, data, len);
				out_len = (UINT32)len + 1;
			}
		}
	} else if (data && len > 0 && kind == CAP_CLIP_IMAGE) {
		const UINT32 png = ClipboardRegisterFormat(s->system, "image/png");
		if (ClipboardSetData(s->system, png, data, (UINT32)len))
			out = ClipboardGetData(s->system, req, &out_len);
		ClipboardEmpty(s->system);
	} else if (data && len > 0 && kind == CAP_CLIP_FILES) {
		const UINT32 uri = ClipboardRegisterFormat(s->system, "text/uri-list");
		const UINT32 file_id = ClipboardRegisterFormat(s->system, FILE_FORMAT_NAME);
		if (cliprdr_file_context_update_client_data(s->file, (const char*)data, len) &&
		    ClipboardSetData(s->system, uri, data, (UINT32)len)) {
			UINT32 dsize = 0;
			FILEDESCRIPTORW* desc = ClipboardGetData(s->system, file_id, &dsize);
			if (desc) {
				const UINT32 flags = cliprdr_file_context_remote_get_flags(s->file);
				if (cliprdr_serialize_file_list_ex(flags, desc, dsize / sizeof(FILEDESCRIPTORW),
				                                   &out, &out_len) != 0) {
					out = NULL;
					out_len = 0;
				}
				free(desc);
			}
		}
		ClipboardEmpty(s->system);
	}

	(void)clip_send_data_response(s, out, out_len);
	pthread_mutex_unlock(&s->clip_lock);
	free(out);
}

static void clip_connected(CapSession* s, CliprdrClientContext* clip)
{
	pthread_mutex_lock(&s->clip_lock);
	s->clip = clip;
	clip->MonitorReady = clip_monitor_ready;
	clip->ServerCapabilities = clip_server_caps;
	clip->ServerFormatList = clip_server_format_list;
	clip->ServerFormatListResponse = clip_server_format_list_response;
	clip->ServerFormatDataRequest = clip_server_data_request;
	clip->ServerFormatDataResponse = clip_server_data_response;
	(void)cliprdr_file_context_init(s->file, clip);
	pthread_mutex_unlock(&s->clip_lock);
}

static void clip_disconnected(CapSession* s, CliprdrClientContext* clip)
{
	pthread_mutex_lock(&s->clip_lock);
	(void)cliprdr_file_context_uninit(s->file, clip);
	s->clip = NULL;
	s->clip_synced = 0;
	pthread_mutex_unlock(&s->clip_lock);
}

/* ------------------------------------------------------------------ */
/* Display control                                                     */

static UINT disp_caps(DispClientContext* disp, UINT32 maxNumMonitors, UINT32 maxMonitorAreaFactorA,
                      UINT32 maxMonitorAreaFactorB)
{
	(void)maxNumMonitors;
	(void)maxMonitorAreaFactorA;
	(void)maxMonitorAreaFactorB;
	CapSession* s = (CapSession*)disp->custom;
	s->disp_ready = 1;
	if (s->pending_w && s->pending_h)
		send_layout(s, s->pending_w, s->pending_h, s->pending_scale);
	return CHANNEL_RC_OK;
}

/* ------------------------------------------------------------------ */
/* Channels                                                            */

static void on_channel_connected(void* context, const ChannelConnectedEventArgs* e)
{
	CapSession* s = S((rdpContext*)context);
	if (strcmp(e->name, CLIPRDR_SVC_CHANNEL_NAME) == 0) {
		clip_connected(s, (CliprdrClientContext*)e->pInterface);
	} else if (strcmp(e->name, DISP_DVC_CHANNEL_NAME) == 0) {
		s->disp = (DispClientContext*)e->pInterface;
		s->disp->custom = s;
		s->disp->DisplayControlCaps = disp_caps;
	} else {
		freerdp_client_OnChannelConnectedEventHandler(context, e);
	}
}

static void on_channel_disconnected(void* context, const ChannelDisconnectedEventArgs* e)
{
	CapSession* s = S((rdpContext*)context);
	if (strcmp(e->name, CLIPRDR_SVC_CHANNEL_NAME) == 0) {
		clip_disconnected(s, (CliprdrClientContext*)e->pInterface);
	} else if (strcmp(e->name, DISP_DVC_CHANNEL_NAME) == 0) {
		s->disp = NULL;
		s->disp_ready = 0;
	} else {
		freerdp_client_OnChannelDisconnectedEventHandler(context, e);
	}
}

/* ------------------------------------------------------------------ */
/* Connection callbacks                                                */

static BOOL cap_pre_connect(freerdp* instance)
{
	rdpSettings* settings = instance->context->settings;
	if (!freerdp_settings_set_uint32(settings, FreeRDP_OsMajorType, OSMAJORTYPE_UNIX))
		return FALSE;
	if (!freerdp_settings_set_uint32(settings, FreeRDP_OsMinorType, OSMINORTYPE_PSEUDO_XSERVER))
		return FALSE;
	if (!freerdp_settings_set_bool(settings, FreeRDP_SoftwareGdi, TRUE))
		return FALSE;
	PubSub_SubscribeChannelConnected(instance->context->pubSub, on_channel_connected);
	PubSub_SubscribeChannelDisconnected(instance->context->pubSub, on_channel_disconnected);
	return TRUE;
}

static BOOL cap_post_connect(freerdp* instance)
{
	rdpContext* context = instance->context;
	CapSession* s = S(context);

	if (!gdi_init(instance, PIXEL_FORMAT_BGRA32))
		return FALSE;

	rdpPointer pointer = { 0 };
	pointer.size = sizeof(CapPointer);
	pointer.New = cap_pointer_new;
	pointer.Free = cap_pointer_free;
	pointer.Set = cap_pointer_set;
	pointer.SetNull = cap_pointer_set_null;
	pointer.SetDefault = cap_pointer_set_default;
	pointer.SetPosition = cap_pointer_set_position;
	graphics_register_pointer(context->graphics, &pointer);

	context->update->BeginPaint = cap_begin_paint;
	context->update->EndPaint = cap_end_paint;
	context->update->DesktopResize = cap_desktop_resize;
	context->update->PlaySound = cap_play_sound;
	context->update->SetKeyboardIndicators = cap_keyboard_indicators;
	context->update->SetKeyboardImeStatus = cap_keyboard_ime;

	if (s->cb.connected)
		s->cb.connected(s->cb.user, context->gdi->width, context->gdi->height);
	return TRUE;
}

static void cap_post_disconnect(freerdp* instance)
{
	if (!instance || !instance->context)
		return;
	PubSub_UnsubscribeChannelConnected(instance->context->pubSub, on_channel_connected);
	PubSub_UnsubscribeChannelDisconnected(instance->context->pubSub, on_channel_disconnected);
	gdi_free(instance);
}

static BOOL cap_authenticate(freerdp* instance, char** username, char** password, char** domain,
                             rdp_auth_reason reason)
{
	CapSession* s = S(instance->context);
	const int gateway = (reason == GW_AUTH_HTTP || reason == GW_AUTH_RDG || reason == GW_AUTH_RPC);
	if (reason != AUTH_SMARTCARD_PIN && username && *username && **username && password &&
	    *password && **password)
		return TRUE;
	if (!s->cb.authenticate)
		return FALSE;

	char* u = NULL;
	char* d = NULL;
	char* p = NULL;
	if (!s->cb.authenticate(s->cb.user, gateway, &u, &d, &p)) {
		free(u);
		free(d);
		free(p);
		freerdp_set_last_error_if_not(instance->context, FREERDP_ERROR_CONNECT_CANCELLED);
		return FALSE;
	}
	if (username) {
		free(*username);
		*username = u;
	} else
		free(u);
	if (domain) {
		free(*domain);
		*domain = d;
	} else
		free(d);
	if (password) {
		free(*password);
		*password = p;
	} else
		free(p);
	return TRUE;
}

static DWORD cap_verify_cert(freerdp* instance, const char* host, UINT16 port,
                             const char* common_name, const char* subject, const char* issuer,
                             const char* fingerprint, DWORD flags)
{
	(void)flags;
	CapSession* s = S(instance->context);
	if (!s->cb.certificate)
		return 0;
	return (DWORD)s->cb.certificate(s->cb.user, host, port, common_name, subject, issuer,
	                                fingerprint, 0);
}

static DWORD cap_verify_changed_cert(freerdp* instance, const char* host, UINT16 port,
                                     const char* common_name, const char* subject,
                                     const char* issuer, const char* new_fingerprint,
                                     const char* old_subject, const char* old_issuer,
                                     const char* old_fingerprint, DWORD flags)
{
	(void)old_subject;
	(void)old_issuer;
	(void)old_fingerprint;
	(void)flags;
	CapSession* s = S(instance->context);
	if (!s->cb.certificate)
		return 0;
	return (DWORD)s->cb.certificate(s->cb.user, host, port, common_name, subject, issuer,
	                                new_fingerprint, 1);
}

static BOOL cap_gateway_message(freerdp* instance, UINT32 type, BOOL isDisplayMandatory,
                                BOOL isConsentMandatory, size_t length, const WCHAR* message)
{
	(void)type;
	CapSession* s = S(instance->context);
	if (!isDisplayMandatory && !isConsentMandatory)
		return TRUE;
	char* text = ConvertWCharNToUtf8Alloc(message, length, NULL);
	int ok = 1;
	if (s->cb.consent)
		ok = s->cb.consent(s->cb.user, text ? text : "");
	free(text);
	return isConsentMandatory ? (ok != 0) : TRUE;
}

static int cap_logon_error_info(freerdp* instance, UINT32 data, UINT32 type)
{
	(void)instance;
	(void)data;
	(void)type;
	return 1;
}

static BOOL cap_client_new(freerdp* instance, rdpContext* context)
{
	(void)context;
	instance->PreConnect = cap_pre_connect;
	instance->PostConnect = cap_post_connect;
	instance->PostDisconnect = cap_post_disconnect;
	instance->AuthenticateEx = cap_authenticate;
	instance->VerifyCertificateEx = cap_verify_cert;
	instance->VerifyChangedCertificateEx = cap_verify_changed_cert;
	instance->PresentGatewayMessage = cap_gateway_message;
	instance->LogonErrorInfo = cap_logon_error_info;
	return TRUE;
}

static void cap_client_free(freerdp* instance, rdpContext* context)
{
	(void)instance;
	(void)context;
}

static int cap_client_start(rdpContext* context)
{
	(void)context;
	return 0;
}

static int cap_client_stop(rdpContext* context)
{
	(void)context;
	return 0;
}

/* ------------------------------------------------------------------ */
/* Session                                                             */

CapSession* cap_session_new(int argc, char** argv, const CapCallbacks* cb, const char** error)
{
	static const char* err_alloc = "Sem memória";
	static const char* err_args = "Argumentos inválidos";

	CapSession* s = calloc(1, sizeof(CapSession));
	if (!s) {
		*error = err_alloc;
		return NULL;
	}
	s->cb = *cb;
	pthread_mutex_init(&s->queue_lock, NULL);
	pthread_mutex_init(&s->clip_lock, NULL);
	s->wake = CreateEventA(NULL, TRUE, FALSE, NULL);
	s->system = ClipboardCreate();
	s->file = cliprdr_file_context_new(s);
	if (s->file)
		(void)cliprdr_file_context_set_locally_available(s->file, TRUE);

	RDP_CLIENT_ENTRY_POINTS ep = { 0 };
	ep.Size = sizeof(RDP_CLIENT_ENTRY_POINTS);
	ep.Version = RDP_CLIENT_INTERFACE_VERSION;
	ep.ContextSize = sizeof(CapContext);
	ep.ClientNew = cap_client_new;
	ep.ClientFree = cap_client_free;
	ep.ClientStart = cap_client_start;
	ep.ClientStop = cap_client_stop;

	rdpContext* context = freerdp_client_context_new(&ep);
	if (!s->wake || !s->system || !s->file || !context) {
		if (context)
			freerdp_client_context_free(context);
		*error = err_alloc;
		cap_session_free(s);
		return NULL;
	}
	((CapContext*)context)->s = s;
	s->context = context;
	s->instance = context->instance;

	const int status =
	    freerdp_client_settings_parse_command_line_arguments(context->settings, argc, argv, FALSE);
	if (status != 0) {
		*error = err_args;
		cap_session_free(s);
		return NULL;
	}
	/* The view is the window: no fullscreen / multimon handling here. */
	(void)freerdp_settings_set_bool(context->settings, FreeRDP_Fullscreen, FALSE);
	(void)freerdp_settings_set_bool(context->settings, FreeRDP_UseMultimon, FALSE);
	return s;
}

static int is_auth_error(UINT32 e)
{
	return e == FREERDP_ERROR_AUTHENTICATION_FAILED || e == FREERDP_ERROR_CONNECT_LOGON_FAILURE ||
	       e == FREERDP_ERROR_CONNECT_WRONG_PASSWORD ||
	       e == FREERDP_ERROR_CONNECT_PASSWORD_EXPIRED ||
	       e == FREERDP_ERROR_CONNECT_PASSWORD_MUST_CHANGE ||
	       e == FREERDP_ERROR_CONNECT_PASSWORD_CERTAINLY_EXPIRED ||
	       e == FREERDP_ERROR_CONNECT_NO_OR_MISSING_CREDENTIALS;
}

static void* rdp_thread(void* arg)
{
	CapSession* s = arg;
	freerdp* instance = s->instance;
	rdpContext* context = s->context;
	int kind = CAP_DISCONNECT_NORMAL;
	UINT32 code = 0;
	const char* message = NULL;
	const char* name = NULL;

	if (!freerdp_connect(instance)) {
		code = freerdp_get_last_error(context);
		if (s->stop_requested || code == FREERDP_ERROR_CONNECT_CANCELLED)
			kind = CAP_DISCONNECT_NORMAL;
		else if (is_auth_error(code))
			kind = CAP_DISCONNECT_AUTH;
		else
			kind = CAP_DISCONNECT_ERROR;
		message = freerdp_get_last_error_string(code);
		name = freerdp_get_last_error_name(code);
		goto done;
	}

	while (!freerdp_shall_disconnect_context(context) && !s->stop_requested) {
		HANDLE handles[MAXIMUM_WAIT_OBJECTS] = { 0 };
		DWORD n = freerdp_get_event_handles(context, handles, ARRAYSIZE(handles) - 1);
		if (n == 0)
			break;
		handles[n++] = s->wake;
		const DWORD status = WaitForMultipleObjects(n, handles, FALSE, 250);
		if (status == WAIT_FAILED)
			break;

		drain_queue(s);

		if (!freerdp_check_event_handles(context)) {
			if (!s->stop_requested && client_auto_reconnect(instance))
				continue;
			break;
		}
	}

	{
		const UINT32 info = freerdp_error_info(instance);
		code = freerdp_get_last_error(context);
		if (s->stop_requested) {
			kind = CAP_DISCONNECT_NORMAL;
		} else if (code != 0 && code != FREERDP_ERROR_CONNECT_CANCELLED) {
			kind = is_auth_error(code) ? CAP_DISCONNECT_AUTH : CAP_DISCONNECT_ERROR;
			message = freerdp_get_last_error_string(code);
			name = freerdp_get_last_error_name(code);
		} else if (info != 0) {
			code = info;
			message = freerdp_get_error_info_string(info);
			name = freerdp_get_error_info_name(info);
			/* logoff / user disconnect / replaced by another connection are normal */
			kind = (info == ERRINFO_LOGOFF_BY_USER || info == ERRINFO_RPC_INITIATED_DISCONNECT ||
			        info == ERRINFO_RPC_INITIATED_LOGOFF ||
			        info == ERRINFO_RPC_INITIATED_DISCONNECT_BY_USER ||
			        info == ERRINFO_DISCONNECTED_BY_OTHER_CONNECTION)
			           ? CAP_DISCONNECT_NORMAL
			           : CAP_DISCONNECT_ERROR;
		}
	}
	freerdp_disconnect(instance);

done:
	if (s->cb.disconnected)
		s->cb.disconnected(s->cb.user, kind, code, name, message);
	return NULL;
}

int cap_session_start(CapSession* s)
{
	if (pthread_create(&s->thread, NULL, rdp_thread, s) != 0)
		return 0;
	s->thread_started = 1;
	return 1;
}

void cap_session_stop(CapSession* s)
{
	s->stop_requested = 1;
	if (s->context) {
		freerdp_set_last_error_if_not(s->context, FREERDP_ERROR_CONNECT_CANCELLED);
		(void)freerdp_abort_connect_context(s->context);
	}
	SetEvent(s->wake);
}

void cap_session_free(CapSession* s)
{
	if (!s)
		return;
	if (s->thread_started) {
		cap_session_stop(s);
		pthread_join(s->thread, NULL);
	}
	if (s->context)
		freerdp_client_context_free(s->context);
	if (s->file)
		cliprdr_file_context_free(s->file);
	if (s->system)
		ClipboardDestroy(s->system);
	if (s->wake)
		(void)CloseHandle(s->wake);
	free(s->queue);
	pthread_mutex_destroy(&s->queue_lock);
	pthread_mutex_destroy(&s->clip_lock);
	free(s);
}

const uint8_t* cap_frame_lock(CapSession* s, uint32_t* width, uint32_t* height, uint32_t* stride)
{
	rdp_update_lock(s->context->update);
	rdpGdi* gdi = s->context ? s->context->gdi : NULL;
	if (!gdi || !gdi->primary_buffer) {
		*width = *height = *stride = 0;
		return NULL;
	}
	*width = gdi->width;
	*height = gdi->height;
	*stride = gdi->stride;
	return gdi->primary_buffer;
}

void cap_frame_unlock(CapSession* s)
{
	rdp_update_unlock(s->context->update);
}

void cap_send_key(CapSession* s, int down, uint32_t evdev)
{
	if (evdev == 119) { /* KEY_PAUSE */
		if (down)
			queue_push(s, EV_PAUSE, 0, 0, 0, 0);
		return;
	}
	const uint32_t sc = evdev_to_rdp(evdev);
	if (sc)
		queue_push(s, EV_KEY, down ? 1 : 0, sc, 0, 0);
}

static uint32_t clamp16(int32_t v)
{
	return v < 0 ? 0 : (v > 65535 ? 65535 : (uint32_t)v);
}

void cap_send_mouse_move(CapSession* s, int32_t x, int32_t y)
{
	queue_push(s, EV_MOUSE, PTR_FLAGS_MOVE, clamp16(x), clamp16(y), 0);
}

void cap_send_mouse_button(CapSession* s, int button, int down, int32_t x, int32_t y)
{
	uint32_t flags = 0;
	switch (button) {
		case 1: flags = PTR_FLAGS_BUTTON1; break;
		case 2: flags = PTR_FLAGS_BUTTON3; break;
		case 3: flags = PTR_FLAGS_BUTTON2; break;
		case 8:
			queue_push(s, EV_EXTMOUSE, PTR_XFLAGS_BUTTON1 | (down ? PTR_XFLAGS_DOWN : 0),
			           clamp16(x), clamp16(y), 0);
			return;
		case 9:
			queue_push(s, EV_EXTMOUSE, PTR_XFLAGS_BUTTON2 | (down ? PTR_XFLAGS_DOWN : 0),
			           clamp16(x), clamp16(y), 0);
			return;
		default: return;
	}
	if (down)
		flags |= PTR_FLAGS_DOWN;
	queue_push(s, EV_MOUSE, flags, clamp16(x), clamp16(y), 0);
}

void cap_send_wheel(CapSession* s, int horizontal, int32_t delta, int32_t x, int32_t y)
{
	while (delta != 0) {
		int32_t step = delta > 0xFF ? 0xFF : (delta < -0xFF ? -0xFF : delta);
		delta -= step;
		uint32_t flags = horizontal ? PTR_FLAGS_HWHEEL : PTR_FLAGS_WHEEL;
		uint32_t value;
		if (step < 0) {
			flags |= PTR_FLAGS_WHEEL_NEGATIVE;
			value = (uint32_t)(0x100 + step) & 0xFF;
		} else {
			value = (uint32_t)step;
		}
		queue_push(s, EV_MOUSE, flags | value, clamp16(x), clamp16(y), 0);
	}
}

void cap_send_focus_in(CapSession* s, uint32_t lock_flags)
{
	queue_push(s, EV_FOCUS, lock_flags, 0, 0, 0);
}

void cap_send_ctrl_alt_del(CapSession* s)
{
	queue_push(s, EV_KEY, 1, 0x1D, 0, 0);  /* LCtrl */
	queue_push(s, EV_KEY, 1, 0x38, 0, 0);  /* LAlt */
	queue_push(s, EV_KEY, 1, 0x153, 0, 0); /* Delete */
	queue_push(s, EV_KEY, 0, 0x153, 0, 0);
	queue_push(s, EV_KEY, 0, 0x38, 0, 0);
	queue_push(s, EV_KEY, 0, 0x1D, 0, 0);
}

void cap_request_resize(CapSession* s, uint32_t width, uint32_t height, uint32_t scale)
{
	queue_push(s, EV_RESIZE, width, height, scale, 0);
}

void cap_suppress_output(CapSession* s, int suppress)
{
	queue_push(s, EV_SUPPRESS, suppress ? 1 : 0, 0, 0, 0);
}
