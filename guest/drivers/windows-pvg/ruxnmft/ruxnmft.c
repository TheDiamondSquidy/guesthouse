// SPDX-License-Identifier: MIT
#define COBJMACROS
#define INITGUID
#include <windows.h>
#include <mfapi.h>
#include <mfidl.h>
#include <mftransform.h>
#include <mferror.h>
#include <stdlib.h>
#include <string.h>
#include "vdec_proto.h"

struct vdec_conn;
typedef void (*vdec_frame_cb)(void *ctx, uint32_t w, uint32_t h, uint64_t pts,
			      const BYTE *nv12, uint32_t nv12_bytes);
struct vdec_conn *vdec_open(uint32_t codec, uint32_t width, uint32_t height,
			    const void *extradata, uint32_t extra_len);
BOOL vdec_decode(struct vdec_conn *c, const void *au, uint32_t len, uint64_t pts,
		 vdec_frame_cb on_frame, void *ctx);
BOOL vdec_flush(struct vdec_conn *c);
void vdec_close(struct vdec_conn *c);

// {9D7A2F10-6B22-4C11-8810-5255584E5601}
DEFINE_GUID(CLSID_RuxnVdecMft, 0x9d7a2f10, 0x6b22, 0x4c11, 0x88, 0x10, 0x52, 0x55, 0x58, 0x4e, 0x56, 0x01);

static volatile LONG g_dll_refs = 0;

struct decoded_frame {
	BYTE *data;
	uint32_t bytes;
	uint32_t w;
	uint32_t h;
	uint64_t pts;
};

#define MAX_OUT_QUEUE 8

struct ruxn_mft {
	IMFTransform iface;
	volatile LONG refs;
	CRITICAL_SECTION lock;
	IMFMediaType *in_type;
	IMFMediaType *out_type;
	uint32_t codec;
	uint32_t width;
	uint32_t height;
	struct vdec_conn *conn;
	struct decoded_frame queue[MAX_OUT_QUEUE];
	uint32_t q_head;
	uint32_t q_count;
};

static inline struct ruxn_mft *mft_of(IMFTransform *p) { return (struct ruxn_mft *)p; }

static void free_queue(struct ruxn_mft *m)
{
	while (m->q_count > 0) {
		free(m->queue[m->q_head].data);
		m->queue[m->q_head].data = NULL;
		m->q_head = (m->q_head + 1) % MAX_OUT_QUEUE;
		m->q_count--;
	}
}

static void on_vdec_frame(void *ctx, uint32_t w, uint32_t h, uint64_t pts,
			  const BYTE *nv12, uint32_t nv12_bytes)
{
	struct ruxn_mft *m = (struct ruxn_mft *)ctx;
	if (m->q_count >= MAX_OUT_QUEUE)
		return;
	BYTE *copy = (BYTE *)malloc(nv12_bytes);
	if (!copy)
		return;
	memcpy(copy, nv12, nv12_bytes);
	uint32_t tail = (m->q_head + m->q_count) % MAX_OUT_QUEUE;
	m->queue[tail].data = copy;
	m->queue[tail].bytes = nv12_bytes;
	m->queue[tail].w = w;
	m->queue[tail].h = h;
	m->queue[tail].pts = pts;
	m->q_count++;
	m->width = w;
	m->height = h;
}

static HRESULT STDMETHODCALLTYPE mft_qi(IMFTransform *This, REFIID riid, void **ppv)
{
	if (!ppv) return E_POINTER;
	if (IsEqualIID(riid, &IID_IUnknown) || IsEqualIID(riid, &IID_IMFTransform)) {
		*ppv = This;
		IMFTransform_AddRef(This);
		return S_OK;
	}
	*ppv = NULL;
	return E_NOINTERFACE;
}

static ULONG STDMETHODCALLTYPE mft_addref(IMFTransform *This)
{
	return (ULONG)InterlockedIncrement(&mft_of(This)->refs);
}

static ULONG STDMETHODCALLTYPE mft_release(IMFTransform *This)
{
	struct ruxn_mft *m = mft_of(This);
	ULONG r = (ULONG)InterlockedDecrement(&m->refs);
	if (r == 0) {
		free_queue(m);
		if (m->conn) vdec_close(m->conn);
		if (m->in_type) IMFMediaType_Release(m->in_type);
		if (m->out_type) IMFMediaType_Release(m->out_type);
		DeleteCriticalSection(&m->lock);
		free(m);
		InterlockedDecrement(&g_dll_refs);
	}
	return r;
}

static HRESULT STDMETHODCALLTYPE mft_get_stream_limits(IMFTransform *T, DWORD *imin, DWORD *imax, DWORD *omin, DWORD *omax)
{
	(void)T;
	if (!imin || !imax || !omin || !omax) return E_POINTER;
	*imin = *imax = *omin = *omax = 1;
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE mft_get_stream_count(IMFTransform *T, DWORD *in, DWORD *out)
{
	(void)T;
	if (!in || !out) return E_POINTER;
	*in = *out = 1;
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE mft_get_stream_ids(IMFTransform *T, DWORD isz, DWORD *in, DWORD osz, DWORD *out)
{
	(void)T; (void)isz; (void)in; (void)osz; (void)out;
	return E_NOTIMPL;
}

static HRESULT STDMETHODCALLTYPE mft_get_in_info(IMFTransform *T, DWORD id, MFT_INPUT_STREAM_INFO *info)
{
	(void)T;
	if (id != 0) return MF_E_INVALIDSTREAMNUMBER;
	if (!info) return E_POINTER;
	memset(info, 0, sizeof(*info));
	info->dwFlags = MFT_INPUT_STREAM_WHOLE_SAMPLES | MFT_INPUT_STREAM_SINGLE_SAMPLE_PER_BUFFER;
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE mft_get_out_info(IMFTransform *T, DWORD id, MFT_OUTPUT_STREAM_INFO *info)
{
	struct ruxn_mft *m = mft_of(T);
	if (id != 0) return MF_E_INVALIDSTREAMNUMBER;
	if (!info) return E_POINTER;
	memset(info, 0, sizeof(*info));
	info->dwFlags = MFT_OUTPUT_STREAM_WHOLE_SAMPLES | MFT_OUTPUT_STREAM_SINGLE_SAMPLE_PER_BUFFER;
	uint32_t w = m->width ? m->width : 1920;
	uint32_t h = m->height ? m->height : 1080;
	info->cbSize = w * h + w * ((h + 1) / 2);
	info->cbAlignment = 16;
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE mft_get_attrs(IMFTransform *T, IMFAttributes **a) { (void)T; (void)a; return E_NOTIMPL; }
static HRESULT STDMETHODCALLTYPE mft_get_in_attrs(IMFTransform *T, DWORD id, IMFAttributes **a) { (void)T; (void)id; (void)a; return E_NOTIMPL; }
static HRESULT STDMETHODCALLTYPE mft_get_out_attrs(IMFTransform *T, DWORD id, IMFAttributes **a) { (void)T; (void)id; (void)a; return E_NOTIMPL; }
static HRESULT STDMETHODCALLTYPE mft_del_in(IMFTransform *T, DWORD id) { (void)T; (void)id; return E_NOTIMPL; }
static HRESULT STDMETHODCALLTYPE mft_add_in(IMFTransform *T, DWORD n, DWORD *ids) { (void)T; (void)n; (void)ids; return E_NOTIMPL; }

static HRESULT STDMETHODCALLTYPE mft_get_in_avail(IMFTransform *T, DWORD id, DWORD idx, IMFMediaType **type)
{
	(void)T;
	if (id != 0) return MF_E_INVALIDSTREAMNUMBER;
	if (!type) return E_POINTER;
	if (idx > 1) return MF_E_NO_MORE_TYPES;
	IMFMediaType *mt = NULL;
	HRESULT hr = MFCreateMediaType(&mt);
	if (FAILED(hr)) return hr;
	IMFMediaType_SetGUID(mt, &MF_MT_MAJOR_TYPE, &MFMediaType_Video);
	IMFMediaType_SetGUID(mt, &MF_MT_SUBTYPE, idx == 0 ? &MFVideoFormat_H264 : &MFVideoFormat_HEVC);
	*type = mt;
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE mft_get_out_avail(IMFTransform *T, DWORD id, DWORD idx, IMFMediaType **type)
{
	struct ruxn_mft *m = mft_of(T);
	if (id != 0) return MF_E_INVALIDSTREAMNUMBER;
	if (!type) return E_POINTER;
	if (idx > 0) return MF_E_NO_MORE_TYPES;
	if (!m->in_type) return MF_E_TRANSFORM_TYPE_NOT_SET;
	IMFMediaType *mt = NULL;
	HRESULT hr = MFCreateMediaType(&mt);
	if (FAILED(hr)) return hr;
	IMFMediaType_SetGUID(mt, &MF_MT_MAJOR_TYPE, &MFMediaType_Video);
	IMFMediaType_SetGUID(mt, &MF_MT_SUBTYPE, &MFVideoFormat_NV12);
	IMFMediaType_SetUINT32(mt, &MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive);
	UINT32 w = m->width ? m->width : 640, h = m->height ? m->height : 360;
	IMFMediaType_SetUINT64(mt, &MF_MT_FRAME_SIZE, ((UINT64)w << 32) | h);
	*type = mt;
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE mft_set_in(IMFTransform *T, DWORD id, IMFMediaType *type, DWORD flags)
{
	struct ruxn_mft *m = mft_of(T);
	if (id != 0) return MF_E_INVALIDSTREAMNUMBER;
	if (!type) {
		if (flags & MFT_SET_TYPE_TEST_ONLY) return S_OK;
		EnterCriticalSection(&m->lock);
		if (m->in_type) { IMFMediaType_Release(m->in_type); m->in_type = NULL; }
		if (m->conn) { vdec_close(m->conn); m->conn = NULL; }
		LeaveCriticalSection(&m->lock);
		return S_OK;
	}
	GUID major = {0}, sub = {0};
	if (FAILED(IMFMediaType_GetMajorType(type, &major)) || !IsEqualGUID(&major, &MFMediaType_Video))
		return MF_E_INVALIDMEDIATYPE;
	if (FAILED(IMFMediaType_GetGUID(type, &MF_MT_SUBTYPE, &sub)))
		return MF_E_INVALIDMEDIATYPE;
	uint32_t codec = 0;
	if (IsEqualGUID(&sub, &MFVideoFormat_H264)) codec = VDEC_CODEC_H264;
	else if (IsEqualGUID(&sub, &MFVideoFormat_HEVC) || IsEqualGUID(&sub, &MFVideoFormat_HEVC_ES)) codec = VDEC_CODEC_HEVC;
	else return MF_E_INVALIDMEDIATYPE;
	if (flags & MFT_SET_TYPE_TEST_ONLY)
		return S_OK;

	UINT32 w = 0, h = 0;
	UINT64 wh = 0;
	if (SUCCEEDED(IMFMediaType_GetUINT64(type, &MF_MT_FRAME_SIZE, &wh))) {
		w = (UINT32)(wh >> 32);
		h = (UINT32)(wh & 0xffffffffu);
	}
	EnterCriticalSection(&m->lock);
	if (m->in_type) IMFMediaType_Release(m->in_type);
	m->in_type = type;
	IMFMediaType_AddRef(type);
	m->codec = codec;
	if (w && h) { m->width = w; m->height = h; }
	if (m->conn) { vdec_close(m->conn); m->conn = NULL; }
	m->conn = vdec_open(codec, m->width, m->height, NULL, 0);
	HRESULT hr = m->conn ? S_OK : MF_E_UNEXPECTED;
	LeaveCriticalSection(&m->lock);
	return hr;
}

static HRESULT STDMETHODCALLTYPE mft_set_out(IMFTransform *T, DWORD id, IMFMediaType *type, DWORD flags)
{
	struct ruxn_mft *m = mft_of(T);
	if (id != 0) return MF_E_INVALIDSTREAMNUMBER;
	if (!type) {
		if (flags & MFT_SET_TYPE_TEST_ONLY) return S_OK;
		EnterCriticalSection(&m->lock);
		if (m->out_type) { IMFMediaType_Release(m->out_type); m->out_type = NULL; }
		LeaveCriticalSection(&m->lock);
		return S_OK;
	}
	GUID major = {0}, sub = {0};
	if (FAILED(IMFMediaType_GetMajorType(type, &major)) || !IsEqualGUID(&major, &MFMediaType_Video))
		return MF_E_INVALIDMEDIATYPE;
	if (FAILED(IMFMediaType_GetGUID(type, &MF_MT_SUBTYPE, &sub)) || !IsEqualGUID(&sub, &MFVideoFormat_NV12))
		return MF_E_INVALIDMEDIATYPE;
	if (flags & MFT_SET_TYPE_TEST_ONLY)
		return S_OK;
	EnterCriticalSection(&m->lock);
	if (m->out_type) IMFMediaType_Release(m->out_type);
	m->out_type = type;
	IMFMediaType_AddRef(type);
	LeaveCriticalSection(&m->lock);
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE mft_get_in_cur(IMFTransform *T, DWORD id, IMFMediaType **t)
{
	struct ruxn_mft *m = mft_of(T);
	if (id != 0) return MF_E_INVALIDSTREAMNUMBER;
	if (!t) return E_POINTER;
	if (!m->in_type) return MF_E_TRANSFORM_TYPE_NOT_SET;
	*t = m->in_type; IMFMediaType_AddRef(*t);
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE mft_get_out_cur(IMFTransform *T, DWORD id, IMFMediaType **t)
{
	struct ruxn_mft *m = mft_of(T);
	if (id != 0) return MF_E_INVALIDSTREAMNUMBER;
	if (!t) return E_POINTER;
	if (!m->out_type) return MF_E_TRANSFORM_TYPE_NOT_SET;
	*t = m->out_type; IMFMediaType_AddRef(*t);
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE mft_get_in_status(IMFTransform *T, DWORD id, DWORD *flags)
{
	struct ruxn_mft *m = mft_of(T);
	if (id != 0) return MF_E_INVALIDSTREAMNUMBER;
	if (!flags) return E_POINTER;
	*flags = (m->q_count < MAX_OUT_QUEUE) ? MFT_INPUT_STATUS_ACCEPT_DATA : 0;
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE mft_get_out_status(IMFTransform *T, DWORD *flags)
{
	struct ruxn_mft *m = mft_of(T);
	if (!flags) return E_POINTER;
	*flags = m->q_count > 0 ? MFT_OUTPUT_STATUS_SAMPLE_READY : 0;
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE mft_set_bounds(IMFTransform *T, LONGLONG lo, LONGLONG hi) { (void)T; (void)lo; (void)hi; return E_NOTIMPL; }
static HRESULT STDMETHODCALLTYPE mft_proc_event(IMFTransform *T, DWORD id, IMFMediaEvent *e) { (void)T; (void)id; (void)e; return E_NOTIMPL; }

static HRESULT STDMETHODCALLTYPE mft_proc_msg(IMFTransform *T, MFT_MESSAGE_TYPE msg, ULONG_PTR param)
{
	struct ruxn_mft *m = mft_of(T);
	(void)param;
	EnterCriticalSection(&m->lock);
	if (msg == MFT_MESSAGE_COMMAND_FLUSH) {
		free_queue(m);
		if (m->conn) vdec_flush(m->conn);
	}
	LeaveCriticalSection(&m->lock);
	return S_OK;
}

static HRESULT STDMETHODCALLTYPE mft_proc_input(IMFTransform *T, DWORD id, IMFSample *sample, DWORD flags)
{
	struct ruxn_mft *m = mft_of(T);
	(void)flags;
	if (id != 0) return MF_E_INVALIDSTREAMNUMBER;
	if (!sample) return E_POINTER;
	if (!m->in_type || !m->out_type) return MF_E_TRANSFORM_TYPE_NOT_SET;
	EnterCriticalSection(&m->lock);
	if (m->q_count >= MAX_OUT_QUEUE) {
		LeaveCriticalSection(&m->lock);
		return MF_E_NOTACCEPTING;
	}
	if (!m->conn) {
		m->conn = vdec_open(m->codec, m->width, m->height, NULL, 0);
		if (!m->conn) { LeaveCriticalSection(&m->lock); return MF_E_UNEXPECTED; }
	}
	IMFMediaBuffer *buf = NULL;
	HRESULT hr = IMFSample_ConvertToContiguousBuffer(sample, &buf);
	if (FAILED(hr)) { LeaveCriticalSection(&m->lock); return hr; }
	BYTE *ptr = NULL; DWORD cur_len = 0;
	hr = IMFMediaBuffer_Lock(buf, &ptr, NULL, &cur_len);
	if (SUCCEEDED(hr)) {
		LONGLONG pts = 0;
		IMFSample_GetSampleTime(sample, &pts);
		BOOL ok = vdec_decode(m->conn, ptr, cur_len, (uint64_t)pts, on_vdec_frame, m);
		IMFMediaBuffer_Unlock(buf);
		hr = ok ? S_OK : MF_E_UNEXPECTED;
	}
	IMFMediaBuffer_Release(buf);
	LeaveCriticalSection(&m->lock);
	return hr;
}

static HRESULT STDMETHODCALLTYPE mft_proc_output(IMFTransform *T, DWORD flags, DWORD count,
						 MFT_OUTPUT_DATA_BUFFER *samples, DWORD *status)
{
	struct ruxn_mft *m = mft_of(T);
	(void)flags;
	if (!samples || !status || count < 1) return E_INVALIDARG;
	*status = 0;
	EnterCriticalSection(&m->lock);
	if (m->q_count == 0) {
		LeaveCriticalSection(&m->lock);
		return MF_E_TRANSFORM_NEED_MORE_INPUT;
	}
	struct decoded_frame f = m->queue[m->q_head];
	if (!samples[0].pSample) {
		LeaveCriticalSection(&m->lock);
		return E_INVALIDARG;
	}
	IMFMediaBuffer *buf = NULL;
	HRESULT hr = IMFSample_GetBufferByIndex(samples[0].pSample, 0, &buf);
	if (SUCCEEDED(hr)) {
		BYTE *dst = NULL; DWORD max_len = 0;
		hr = IMFMediaBuffer_Lock(buf, &dst, &max_len, NULL);
		if (SUCCEEDED(hr)) {
			if (max_len < f.bytes) {
				hr = MF_E_BUFFERTOOSMALL;
			} else {
				memcpy(dst, f.data, f.bytes);
				IMFMediaBuffer_SetCurrentLength(buf, f.bytes);
				IMFSample_SetSampleTime(samples[0].pSample, (LONGLONG)f.pts);
			}
			IMFMediaBuffer_Unlock(buf);
		}
		IMFMediaBuffer_Release(buf);
	}
	if (SUCCEEDED(hr)) {
		free(f.data);
		m->queue[m->q_head].data = NULL;
		m->q_head = (m->q_head + 1) % MAX_OUT_QUEUE;
		m->q_count--;
	}
	LeaveCriticalSection(&m->lock);
	return hr;
}

static IMFTransformVtbl g_mft_vtbl = {
	mft_qi, mft_addref, mft_release,
	mft_get_stream_limits, mft_get_stream_count, mft_get_stream_ids,
	mft_get_in_info, mft_get_out_info,
	mft_get_attrs, mft_get_in_attrs, mft_get_out_attrs,
	mft_del_in, mft_add_in,
	mft_get_in_avail, mft_get_out_avail,
	mft_set_in, mft_set_out,
	mft_get_in_cur, mft_get_out_cur,
	mft_get_in_status, mft_get_out_status,
	mft_set_bounds, mft_proc_event, mft_proc_msg, mft_proc_input, mft_proc_output
};

// --- IClassFactory ---
struct class_factory { IClassFactory iface; volatile LONG refs; };
static HRESULT STDMETHODCALLTYPE cf_qi(IClassFactory *T, REFIID riid, void **ppv)
{
	if (!ppv) return E_POINTER;
	if (IsEqualIID(riid, &IID_IUnknown) || IsEqualIID(riid, &IID_IClassFactory)) {
		*ppv = T; IClassFactory_AddRef(T); return S_OK;
	}
	*ppv = NULL; return E_NOINTERFACE;
}
static ULONG STDMETHODCALLTYPE cf_addref(IClassFactory *T) { return (ULONG)InterlockedIncrement(&((struct class_factory *)T)->refs); }
static ULONG STDMETHODCALLTYPE cf_release(IClassFactory *T)
{
	struct class_factory *cf = (struct class_factory *)T;
	ULONG r = (ULONG)InterlockedDecrement(&cf->refs);
	if (r == 0) { free(cf); InterlockedDecrement(&g_dll_refs); }
	return r;
}
static HRESULT STDMETHODCALLTYPE cf_create(IClassFactory *T, IUnknown *outer, REFIID riid, void **ppv)
{
	(void)T;
	if (outer) return CLASS_E_NOAGGREGATION;
	struct ruxn_mft *m = (struct ruxn_mft *)calloc(1, sizeof(*m));
	if (!m) return E_OUTOFMEMORY;
	m->iface.lpVtbl = &g_mft_vtbl;
	m->refs = 1;
	InitializeCriticalSection(&m->lock);
	InterlockedIncrement(&g_dll_refs);
	HRESULT hr = mft_qi(&m->iface, riid, ppv);
	mft_release(&m->iface);
	return hr;
}
static HRESULT STDMETHODCALLTYPE cf_lock(IClassFactory *T, BOOL lock) { (void)T; (void)lock; return S_OK; }
static IClassFactoryVtbl g_cf_vtbl = { cf_qi, cf_addref, cf_release, cf_create, cf_lock };

HRESULT WINAPI DllGetClassObject(REFCLSID clsid, REFIID riid, void **ppv)
{
	if (!ppv) return E_POINTER;
	*ppv = NULL;
	if (!IsEqualCLSID(clsid, &CLSID_RuxnVdecMft)) return CLASS_E_CLASSNOTAVAILABLE;
	struct class_factory *cf = (struct class_factory *)calloc(1, sizeof(*cf));
	if (!cf) return E_OUTOFMEMORY;
	cf->iface.lpVtbl = &g_cf_vtbl;
	cf->refs = 1;
	InterlockedIncrement(&g_dll_refs);
	HRESULT hr = cf_qi(&cf->iface, riid, ppv);
	cf_release(&cf->iface);
	return hr;
}

HRESULT WINAPI DllCanUnloadNow(void) { return g_dll_refs == 0 ? S_OK : S_FALSE; }

HRESULT WINAPI DllRegisterServer(void)
{
	MFT_REGISTER_TYPE_INFO in[2] = {
		{ MFMediaType_Video, MFVideoFormat_H264 },
		{ MFMediaType_Video, MFVideoFormat_HEVC },
	};
	MFT_REGISTER_TYPE_INFO out[1] = { { MFMediaType_Video, MFVideoFormat_NV12 } };
	return MFTRegister(CLSID_RuxnVdecMft, MFT_CATEGORY_VIDEO_DECODER, L"Guesthouse VideoToolbox MFT",
			   MFT_ENUM_FLAG_SYNCMFT, 2, in, 1, out, NULL);
}

HRESULT WINAPI DllUnregisterServer(void) { return MFTUnregister(CLSID_RuxnVdecMft); }
