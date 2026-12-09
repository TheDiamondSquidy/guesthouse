// SPDX-License-Identifier: MIT
#include <windows.h>
#include <stdlib.h>
#include <string.h>
#include "vdec_proto.h"

struct vdec_conn {
	HANDLE pipe;
	CRITICAL_SECTION lock;
	uint32_t session_id;
};

static BOOL write_exact(HANDLE h, const void *buf, DWORD len)
{
	const BYTE *p = (const BYTE *)buf;
	while (len > 0) {
		DWORD wrote = 0;
		if (!WriteFile(h, p, len, &wrote, NULL) || wrote == 0)
			return FALSE;
		p += wrote;
		len -= wrote;
	}
	return TRUE;
}

static BOOL read_exact(HANDLE h, void *buf, DWORD len)
{
	BYTE *p = (BYTE *)buf;
	while (len > 0) {
		DWORD got = 0;
		if (!ReadFile(h, p, len, &got, NULL) || got == 0)
			return FALSE;
		p += got;
		len -= got;
	}
	return TRUE;
}

static BOOL send_hdr(HANDLE h, uint32_t cmd, uint32_t sid, uint32_t payload_len,
		     uint64_t pts, uint32_t w, uint32_t hgt, uint32_t extra)
{
	struct vdec_msg_hdr hdr = {
		.magic = VDEC_MAGIC,
		.cmd = cmd,
		.session_id = sid,
		.payload_len = payload_len,
		.pts_lo = (uint32_t)(pts & 0xffffffffu),
		.pts_hi = (uint32_t)(pts >> 32),
		.w = w,
		.h = hgt,
		.extra = extra,
	};
	return write_exact(h, &hdr, sizeof(hdr));
}

struct vdec_conn *vdec_open(uint32_t codec, uint32_t width, uint32_t height,
			    const void *extradata, uint32_t extra_len)
{
	HANDLE h = CreateFileW(L"\\\\.\\Global\\com.ruxn.guesthouse.vdec",
			       GENERIC_READ | GENERIC_WRITE, 0, NULL, OPEN_EXISTING,
			       FILE_ATTRIBUTE_NORMAL, NULL);
	if (h == INVALID_HANDLE_VALUE)
		return NULL;
	if (!send_hdr(h, VDEC_CMD_OPEN, 0, extra_len, 0, width, height, codec)) {
		CloseHandle(h);
		return NULL;
	}
	if (extra_len > 0 && extradata && !write_exact(h, extradata, extra_len)) {
		CloseHandle(h);
		return NULL;
	}
	struct vdec_msg_hdr rsp;
	if (!read_exact(h, &rsp, sizeof(rsp)) || rsp.magic != VDEC_MAGIC || rsp.cmd != VDEC_RSP_OK) {
		CloseHandle(h);
		return NULL;
	}
	struct vdec_conn *c = (struct vdec_conn *)calloc(1, sizeof(*c));
	if (!c) {
		CloseHandle(h);
		return NULL;
	}
	c->pipe = h;
	c->session_id = rsp.session_id;
	InitializeCriticalSection(&c->lock);
	return c;
}

typedef void (*vdec_frame_cb)(void *ctx, uint32_t w, uint32_t h, uint64_t pts,
			      const BYTE *nv12, uint32_t nv12_bytes);

BOOL vdec_decode(struct vdec_conn *c, const void *au, uint32_t len, uint64_t pts,
		 vdec_frame_cb on_frame, void *ctx)
{
	if (!c || c->pipe == INVALID_HANDLE_VALUE)
		return FALSE;
	EnterCriticalSection(&c->lock);
	BOOL ok = send_hdr(c->pipe, VDEC_CMD_DECODE, c->session_id, len, pts, 0, 0, 0);
	if (ok && len > 0 && au)
		ok = write_exact(c->pipe, au, len);
	while (ok) {
		struct vdec_msg_hdr rsp;
		if (!read_exact(c->pipe, &rsp, sizeof(rsp)) || rsp.magic != VDEC_MAGIC) {
			ok = FALSE;
			break;
		}
		BYTE *buf = NULL;
		if (rsp.payload_len > 0) {
			buf = (BYTE *)malloc(rsp.payload_len);
			if (!buf || !read_exact(c->pipe, buf, rsp.payload_len)) {
				free(buf);
				ok = FALSE;
				break;
			}
		}
		if (rsp.cmd == VDEC_RSP_FRAME) {
			uint64_t fpts = ((uint64_t)rsp.pts_hi << 32) | rsp.pts_lo;
			if (on_frame && buf)
				on_frame(ctx, rsp.w, rsp.h, fpts, buf, rsp.payload_len);
			free(buf);
		} else if (rsp.cmd == VDEC_RSP_DONE) {
			free(buf);
			break;
		} else {
			free(buf);
			ok = FALSE;
			break;
		}
	}
	LeaveCriticalSection(&c->lock);
	return ok;
}

BOOL vdec_flush(struct vdec_conn *c)
{
	if (!c || c->pipe == INVALID_HANDLE_VALUE)
		return FALSE;
	EnterCriticalSection(&c->lock);
	BOOL ok = send_hdr(c->pipe, VDEC_CMD_FLUSH, c->session_id, 0, 0, 0, 0, 0);
	if (ok) {
		struct vdec_msg_hdr rsp;
		ok = read_exact(c->pipe, &rsp, sizeof(rsp)) && rsp.magic == VDEC_MAGIC && rsp.cmd == VDEC_RSP_DONE;
	}
	LeaveCriticalSection(&c->lock);
	return ok;
}

void vdec_close(struct vdec_conn *c)
{
	if (!c)
		return;
	if (c->pipe != INVALID_HANDLE_VALUE) {
		struct vdec_msg_hdr rsp;
		EnterCriticalSection(&c->lock);
		if (send_hdr(c->pipe, VDEC_CMD_CLOSE, c->session_id, 0, 0, 0, 0, 0))
			read_exact(c->pipe, &rsp, sizeof(rsp));
		CloseHandle(c->pipe);
		c->pipe = INVALID_HANDLE_VALUE;
		LeaveCriticalSection(&c->lock);
	}
	DeleteCriticalSection(&c->lock);
	free(c);
}
