// SPDX-License-Identifier: MIT
//
// vtprobe: decodes H.264 and HEVC Annex-B streams through ruxnmft.dll (IMFTransform
// backed by Mac VideoToolbox hardware decoding over com.ruxn.guesthouse.vdec),
// checks NV12 pixels, then converts NV12 -> BGRA8 on the GPU via Track 7a's
// ID3D11VideoProcessor::VideoProcessorBlt and checks final RGB quadrant accuracy.

#include <windows.h>
#include <initguid.h>
#include <d3d11.h>
#include <mfapi.h>
#include <mfidl.h>
#include <mftransform.h>
#include <stdio.h>
#include <stdlib.h>

DEFINE_GUID(CLSID_RuxnVdecMft, 0x9d7a2f10, 0x6b22, 0x4c11, 0x88, 0x10, 0x52, 0x55, 0x58, 0x4e, 0x56, 0x01);

typedef HRESULT (WINAPI *PFN_DLL_GET_CLASS_OBJECT)(REFCLSID, REFIID, void **);

static int near_u8(unsigned got, unsigned want, int tol)
{
	int d = (int)got - (int)want;
	return d >= -tol && d <= tol;
}

static BYTE *read_file(const char *path, DWORD *out_len)
{
	HANDLE f = CreateFileA(path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
	if (f == INVALID_HANDLE_VALUE) return NULL;
	DWORD sz = GetFileSize(f, NULL), got = 0;
	BYTE *buf = (BYTE *)malloc(sz);
	if (buf && !ReadFile(f, buf, sz, &got, NULL)) got = 0;
	CloseHandle(f);
	*out_len = got;
	return buf;
}

static int verify_nv12_via_gpu_vp(const BYTE *nv12, UINT w, UINT h)
{
	ID3D11Device *dev = NULL; ID3D11DeviceContext *ctx = NULL;
	ID3D11VideoDevice *video = NULL; ID3D11VideoContext *vctx = NULL;
	ID3D11VideoProcessorEnumerator *vpenum = NULL; ID3D11VideoProcessor *vp = NULL;
	ID3D11Texture2D *tex_nv12 = NULL, *tex_bgra = NULL, *tex_stg = NULL;
	ID3D11VideoProcessorInputView *iv = NULL; ID3D11VideoProcessorOutputView *ov = NULL;
	HRESULT hr = D3D11CreateDevice(NULL, D3D_DRIVER_TYPE_HARDWARE, NULL, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
				       NULL, 0, D3D11_SDK_VERSION, &dev, NULL, &ctx);
	if (FAILED(hr)) { printf("  D3D11CreateDevice failed: 0x%08lx\n", (unsigned long)hr); return 1; }
	dev->QueryInterface(__uuidof(ID3D11VideoDevice), (void **)&video);
	ctx->QueryInterface(__uuidof(ID3D11VideoContext), (void **)&vctx);
	if (!video || !vctx) { printf("  no ID3D11VideoDevice/Context\n"); return 1; }

	D3D11_VIDEO_PROCESSOR_CONTENT_DESC cd = {};
	cd.InputFrameFormat = D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE;
	cd.InputWidth = w; cd.InputHeight = h;
	cd.OutputWidth = w; cd.OutputHeight = h;
	hr = video->CreateVideoProcessorEnumerator(&cd, &vpenum);
	if (FAILED(hr)) return 1;
	hr = video->CreateVideoProcessor(vpenum, 0, &vp);
	if (FAILED(hr)) return 1;

	D3D11_TEXTURE2D_DESC td = {};
	td.Width = w; td.Height = h; td.MipLevels = 1; td.ArraySize = 1;
	td.Format = DXGI_FORMAT_NV12; td.SampleDesc.Count = 1;
	td.Usage = D3D11_USAGE_DEFAULT;
	td.BindFlags = D3D11_BIND_DECODER | D3D11_BIND_SHADER_RESOURCE;
	D3D11_SUBRESOURCE_DATA init = { nv12, w, 0 };
	hr = dev->CreateTexture2D(&td, &init, &tex_nv12);
	if (FAILED(hr)) return 1;

	td.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
	td.BindFlags = D3D11_BIND_RENDER_TARGET;
	hr = dev->CreateTexture2D(&td, NULL, &tex_bgra);
	if (FAILED(hr)) return 1;

	td.Usage = D3D11_USAGE_STAGING; td.BindFlags = 0; td.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
	hr = dev->CreateTexture2D(&td, NULL, &tex_stg);
	if (FAILED(hr)) return 1;

	D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC ivd = {}; ivd.ViewDimension = D3D11_VPIV_DIMENSION_TEXTURE2D;
	hr = video->CreateVideoProcessorInputView(tex_nv12, vpenum, &ivd, &iv);
	if (FAILED(hr)) return 1;
	D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC ovd = {}; ovd.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D;
	hr = video->CreateVideoProcessorOutputView(tex_bgra, vpenum, &ovd, &ov);
	if (FAILED(hr)) return 1;

	D3D11_VIDEO_PROCESSOR_COLOR_SPACE cs = {}; cs.YCbCr_Matrix = 1;
	vctx->VideoProcessorSetStreamColorSpace(vp, 0, &cs);
	D3D11_VIDEO_PROCESSOR_STREAM st = {}; st.Enable = TRUE; st.pInputSurface = iv;
	hr = vctx->VideoProcessorBlt(vp, ov, 0, 1, &st);
	if (FAILED(hr)) return 1;

	ctx->CopyResource(tex_stg, tex_bgra);
	D3D11_MAPPED_SUBRESOURCE mapped = {};
	hr = ctx->Map(tex_stg, 0, D3D11_MAP_READ, 0, &mapped);
	if (FAILED(hr)) return 1;

	const UINT pts[4][2] = { {w / 4, h / 4}, {3 * w / 4, h / 4}, {w / 4, 3 * h / 4}, {3 * w / 4, 3 * h / 4} };
	const unsigned char want[4][3] = { {255, 0, 0}, {0, 255, 0}, {0, 0, 255}, {255, 255, 255} };
	const char *names[4] = { "red", "green", "blue", "white" };
	int bad = 0;
	for (int i = 0; i < 4; i++) {
		const BYTE *px = (const BYTE *)mapped.pData + pts[i][1] * mapped.RowPitch + pts[i][0] * 4;
		int ok = near_u8(px[2], want[i][0], 16) && near_u8(px[1], want[i][1], 16) && near_u8(px[0], want[i][2], 16);
		printf("  %-5s (%3u,%3u): RGB=(%3u,%3u,%3u) want=(%3u,%3u,%3u) %s\n",
		       names[i], pts[i][0], pts[i][1], px[2], px[1], px[0],
		       want[i][0], want[i][1], want[i][2], ok ? "OK" : "FAIL");
		if (!ok) bad++;
	}
	ctx->Unmap(tex_stg, 0);
	ov->Release(); iv->Release(); tex_stg->Release(); tex_bgra->Release(); tex_nv12->Release();
	vp->Release(); vpenum->Release(); vctx->Release(); video->Release(); ctx->Release(); dev->Release();
	return bad ? 1 : 0;
}

static int run_codec(PFN_DLL_GET_CLASS_OBJECT get_co, const char *label, const GUID *subtype, const char *path)
{
	printf("=== %s (%s) ===\n", label, path);
	DWORD bs_len = 0;
	BYTE *bs = read_file(path, &bs_len);
	if (!bs || bs_len == 0) { printf("  failed to read %s\n", path); return 1; }

	IClassFactory *cf = NULL; IMFTransform *mft = NULL;
	HRESULT hr = get_co(CLSID_RuxnVdecMft, IID_IClassFactory, (void **)&cf);
	if (FAILED(hr) || !cf) { printf("  DllGetClassObject failed: 0x%08lx\n", (unsigned long)hr); free(bs); return 1; }
	hr = cf->CreateInstance(NULL, __uuidof(IMFTransform), (void **)&mft);
	cf->Release();
	if (FAILED(hr) || !mft) { printf("  CreateInstance failed: 0x%08lx\n", (unsigned long)hr); free(bs); return 1; }

	const UINT W = 128, H = 128;
	IMFMediaType *in_mt = NULL, *out_mt = NULL;
	MFCreateMediaType(&in_mt);
	in_mt->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video);
	in_mt->SetGUID(MF_MT_SUBTYPE, *subtype);
	MFSetAttributeSize(in_mt, MF_MT_FRAME_SIZE, W, H);
	hr = mft->SetInputType(0, in_mt, 0);
	in_mt->Release();
	if (FAILED(hr)) { printf("  SetInputType failed: 0x%08lx (check vioser & guesthouse-vdec)\n", (unsigned long)hr); mft->Release(); free(bs); return 1; }

	MFCreateMediaType(&out_mt);
	out_mt->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video);
	out_mt->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_NV12);
	MFSetAttributeSize(out_mt, MF_MT_FRAME_SIZE, W, H);
	hr = mft->SetOutputType(0, out_mt, 0);
	out_mt->Release();
	if (FAILED(hr)) { printf("  SetOutputType failed: 0x%08lx\n", (unsigned long)hr); mft->Release(); free(bs); return 1; }

	IMFSample *in_samp = NULL; IMFMediaBuffer *in_buf = NULL;
	MFCreateSample(&in_samp);
	MFCreateMemoryBuffer(bs_len, &in_buf);
	BYTE *p = NULL;
	in_buf->Lock(&p, NULL, NULL);
	memcpy(p, bs, bs_len);
	in_buf->Unlock();
	in_buf->SetCurrentLength(bs_len);
	in_samp->AddBuffer(in_buf);
	in_samp->SetSampleTime(0);
	in_buf->Release();
	free(bs);

	hr = mft->ProcessInput(0, in_samp, 0);
	in_samp->Release();
	if (FAILED(hr)) { printf("  ProcessInput failed: 0x%08lx\n", (unsigned long)hr); mft->Release(); return 1; }

	DWORD out_bytes = W * H + W * (H / 2);
	IMFSample *out_samp = NULL; IMFMediaBuffer *out_buf = NULL;
	MFCreateSample(&out_samp);
	MFCreateMemoryBuffer(out_bytes, &out_buf);
	out_samp->AddBuffer(out_buf);
	MFT_OUTPUT_DATA_BUFFER odb = {}; odb.pSample = out_samp;
	DWORD status = 0;
	hr = mft->ProcessOutput(0, 1, &odb, &status);
	printf("  ProcessOutput: 0x%08lx\n", (unsigned long)hr);
	int rc = 1;
	if (SUCCEEDED(hr)) {
		BYTE *nv12 = NULL; DWORD nv_len = 0;
		out_buf->Lock(&nv12, NULL, &nv_len);
		printf("  Decoded NV12 bytes: %lu\n", (unsigned long)nv_len);
		rc = verify_nv12_via_gpu_vp(nv12, W, H);
		out_buf->Unlock();
	}
	out_buf->Release(); out_samp->Release(); mft->Release();
	printf("  %s: %s\n", label, rc == 0 ? "PASS" : "FAIL");
	return rc;
}

int main(int argc, char **argv)
{
	const char *h264 = argc > 1 ? argv[1] : "C:\\m1\\test_h264.h264";
	const char *hevc = argc > 2 ? argv[2] : "C:\\m1\\test_hevc.hevc";
	MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET);
	HMODULE dll = LoadLibraryW(L"C:\\m1\\ruxnmft.dll");
	if (!dll) dll = LoadLibraryW(L"ruxnmft.dll");
	PFN_DLL_GET_CLASS_OBJECT get_co = dll ? (PFN_DLL_GET_CLASS_OBJECT)(void *)GetProcAddress(dll, "DllGetClassObject") : NULL;
	if (!get_co) { printf("FAIL: cannot load ruxnmft.dll\n"); return 1; }
	int fail = 0;
	fail |= run_codec(get_co, "H264", &MFVideoFormat_H264, h264);
	fail |= run_codec(get_co, "HEVC", &MFVideoFormat_HEVC, hevc);
	MFShutdown();
	printf("vtprobe: %s\n", fail ? "FAIL" : "PASS");
	return fail;
}
