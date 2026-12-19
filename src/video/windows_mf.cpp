#define NOMINMAX
#include <windows.h>
#include <d3d11.h>
#include <d3d10.h>
#include <algorithm>
#include <dxgi1_2.h>
#include <mfapi.h>
#include <mfidl.h>
#include <mferror.h>
#include <strmif.h>
#include <codecapi.h>
#include <wrl/client.h>
#include <cstdio>
#include <cwchar>
#include <memory>
#include <chrono>
using Microsoft::WRL::ComPtr;
using Clock = std::chrono::steady_clock;

struct MfError {
    const char *stage;
    HRESULT hr;
};

static void check(const char *stage, HRESULT hr) {
    if (FAILED(hr)) throw MfError{stage, hr};
}

struct Runtime {
    bool com = false, mf = false;
    ~Runtime() {
        if (mf) MFShutdown();
        if (com) CoUninitialize();
    }
};

struct Activations {
    IMFActivate **items = nullptr;
    UINT32 count = 0;
    ~Activations() {
        for (UINT32 i = 0; i < count; i++) items[i]->Release();
        CoTaskMemFree(items);
    }
};

struct DeviceLock {
    IMFDXGIDeviceManager *mgr = nullptr;
    HANDLE handle = nullptr;
    DeviceLock(IMFDXGIDeviceManager *m, HANDLE h) : mgr(m), handle(h) {
        if (mgr && handle) {
            ComPtr<ID3D11Device> dev;
            check("LockDevice", mgr->LockDevice(handle, IID_PPV_ARGS(&dev), TRUE));
        }
    }
    ~DeviceLock() {
        if (mgr && handle) mgr->UnlockDevice(handle, FALSE);
    }
};

struct Encoder {
    static constexpr UINT kPool = 4;

    Runtime runtime;
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> context;
    ComPtr<ID3D11VideoContext> video;
    ComPtr<ID3D11VideoDevice> vd;
    ComPtr<IDXGIOutputDuplication> desktop;
    ComPtr<ID3D11VideoProcessorEnumerator> modes;
    ComPtr<ID3D11VideoProcessor> processor;
    ComPtr<ID3D11Texture2D> bgra_copy;
    ComPtr<ID3D11VideoProcessorInputView> in_view;
    ComPtr<ID3D11Texture2D> nv12_pool[kPool];
    ComPtr<ID3D11VideoProcessorOutputView> out_views[kPool];
    ComPtr<IMFDXGIDeviceManager> manager;
    HANDLE device_handle = nullptr;
    ComPtr<IMFTransform> mft;
    ComPtr<IMFMediaEventGenerator> events;
    ComPtr<ICodecAPI> api;
    MFT_OUTPUT_STREAM_INFO output{};
    UINT src_w = 0, src_h = 0, w = 0, h = 0, fps = 0, need = 0;
    UINT slot = 0, current_slot = 0;
    UINT adapter_vendor = 0;
    WCHAR adapter_name[128] = L"(unknown)";
    WCHAR mft_name[256] = L"(unknown)";
    bool has_frame = false;
    bool pending_idr = false;
    bool low_latency_ok = false;
    bool cbr_ok = false;
    bool flush_each_frame = false;
    UINT64 index = 0;
    Clock::time_point start = Clock::now(), next = start;
    // A tracked sample may return to the transform's pool on its last Release.
    ComPtr<IMFSample> output_sample;
    ComPtr<IMFMediaBuffer> locked_output;
    ComPtr<IMFSample> reusable_output_sample;
    ComPtr<IMFMediaBuffer> reusable_output_buf;
    DWORD reusable_output_cap = 0;

    void release_output() {
        if (locked_output) {
            locked_output->Unlock();
            locked_output.Reset();
            output_sample.Reset();
        }
    }

    ~Encoder() {
        release_output();
        if (mft) {
            mft->ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            mft->ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            ComPtr<IMFShutdown> shutdown;
            if (SUCCEEDED(mft.As(&shutdown))) shutdown->Shutdown();
        }
        api.Reset();
        events.Reset();
        mft.Reset();
        if (manager && device_handle) {
            manager->CloseDeviceHandle(device_handle);
            device_handle = nullptr;
        }
    }

    void log_error(const char *where, const MfError &err) const {
        HRESULT removed = device ? device->GetDeviceRemovedReason() : S_OK;
        fprintf(stderr, "[video/mf] %s/%s failed: hr=0x%08lx removed=0x%08lx\n",
            where, err.stage, (unsigned long)err.hr, (unsigned long)removed);
        fflush(stderr);
    }

    void display(int x, int y) {
        ComPtr<IDXGIFactory1> factory;
        check("CreateDXGIFactory1", CreateDXGIFactory1(IID_PPV_ARGS(&factory)));
        for (UINT a = 0;; a++) {
            ComPtr<IDXGIAdapter1> adapter;
            check("EnumAdapters1", factory->EnumAdapters1(a, &adapter));
            DXGI_ADAPTER_DESC1 ad{};
            check("AdapterGetDesc1", adapter->GetDesc1(&ad));
            for (UINT i = 0;; i++) {
                ComPtr<IDXGIOutput> out;
                HRESULT hr = adapter->EnumOutputs(i, &out);
                if (hr == DXGI_ERROR_NOT_FOUND) break;
                check("EnumOutputs", hr);
                DXGI_OUTPUT_DESC desc{};
                check("OutputGetDesc", out->GetDesc(&desc));
                if (!desc.AttachedToDesktop || desc.DesktopCoordinates.left != x || desc.DesktopCoordinates.top != y) continue;
                if (desc.Rotation != DXGI_MODE_ROTATION_IDENTITY) check("OutputRotation", E_NOTIMPL);
                adapter_vendor = ad.VendorId;
                wcsncpy_s(adapter_name, ad.Description, _TRUNCATE);
                src_w = static_cast<UINT>(desc.DesktopCoordinates.right - x);
                src_h = static_cast<UINT>(desc.DesktopCoordinates.bottom - y);

                check("D3D11CreateDevice", D3D11CreateDevice(
                    adapter.Get(), D3D_DRIVER_TYPE_UNKNOWN, nullptr,
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                    nullptr, 0, D3D11_SDK_VERSION, &device, nullptr, &context));
                ComPtr<ID3D10Multithread> lock;
                check("QI_ID3D10Multithread", context.As(&lock));
                lock->SetMultithreadProtected(TRUE);
                ComPtr<IDXGIOutput1> source;
                check("QI_IDXGIOutput1", out.As(&source));
                check("DuplicateOutput", source->DuplicateOutput(device.Get(), &desktop));
                check("QI_ID3D11VideoContext", context.As(&video));
                check("QI_ID3D11VideoDevice", device.As(&vd));

                D3D11_VIDEO_PROCESSOR_CONTENT_DESC c{};
                c.InputFrameFormat = D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE;
                c.InputWidth = src_w;
                c.InputHeight = src_h;
                c.OutputWidth = w;
                c.OutputHeight = h;
                c.InputFrameRate = c.OutputFrameRate = {fps, 1};
                c.Usage = D3D11_VIDEO_USAGE_PLAYBACK_NORMAL;
                check("CreateVideoProcessorEnumerator", vd->CreateVideoProcessorEnumerator(&c, &modes));
                check("CreateVideoProcessor", vd->CreateVideoProcessor(modes.Get(), 0, &processor));
                video->VideoProcessorSetStreamAutoProcessingMode(processor.Get(), 0, FALSE);
                RECT src_rect = {0, 0, static_cast<LONG>(src_w), static_cast<LONG>(src_h)};
                RECT dst_rect = {0, 0, static_cast<LONG>(w), static_cast<LONG>(h)};
                video->VideoProcessorSetStreamSourceRect(processor.Get(), 0, TRUE, &src_rect);
                video->VideoProcessorSetStreamDestRect(processor.Get(), 0, TRUE, &dst_rect);
                video->VideoProcessorSetOutputTargetRect(processor.Get(), TRUE, &dst_rect);

                D3D11_TEXTURE2D_DESC bd{};
                bd.Width = src_w;
                bd.Height = src_h;
                bd.MipLevels = bd.ArraySize = bd.SampleDesc.Count = 1;
                bd.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
                bd.Usage = D3D11_USAGE_DEFAULT;
                bd.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
                check("CreateBgraCopyTexture", device->CreateTexture2D(&bd, nullptr, &bgra_copy));
                D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC ivd{};
                ivd.ViewDimension = D3D11_VPIV_DIMENSION_TEXTURE2D;
                check("CreateVPInputView", vd->CreateVideoProcessorInputView(bgra_copy.Get(), modes.Get(), &ivd, &in_view));

                D3D11_TEXTURE2D_DESC td{};
                td.Width = w;
                td.Height = h;
                td.MipLevels = td.ArraySize = td.SampleDesc.Count = 1;
                td.Format = DXGI_FORMAT_NV12;
                td.Usage = D3D11_USAGE_DEFAULT;
                td.BindFlags = D3D11_BIND_RENDER_TARGET;
                D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC ovd{};
                ovd.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D;
                for (UINT s = 0; s < kPool; s++) {
                    check("CreateNv12Texture", device->CreateTexture2D(&td, nullptr, &nv12_pool[s]));
                    check("CreateVPOutputView", vd->CreateVideoProcessorOutputView(nv12_pool[s].Get(), modes.Get(), &ovd, &out_views[s]));
                }
                return;
            }
        }
    }

    bool set_optional(const GUID &key, ULONG value, bool boolean = false) {
        VARIANT v{};
        if (boolean) {
            v.vt = VT_BOOL;
            v.boolVal = value ? VARIANT_TRUE : VARIANT_FALSE;
        } else {
            v.vt = VT_UI4;
            v.ulVal = value;
        }
        if (api->IsSupported(&key) == S_OK) {
            return SUCCEEDED(api->SetValue(&key, &v));
        }
        return false;
    }

    int set_bitrate(UINT bitrate) {
        // AVEncCommonBufferSize is in bytes: 250ms = (bitrate / 8) * 0.25 = bitrate / 32.
        UINT buffer = std::max<UINT>(bitrate / 32, 65536);
        bool ok = set_optional(CODECAPI_AVEncCommonMeanBitRate, bitrate);
        (void)set_optional(CODECAPI_AVEncCommonMaxBitRate, bitrate);
        (void)set_optional(CODECAPI_AVEncCommonBufferSize, buffer);
        return ok ? 0 : -1;
    }

    void open(int x, int y, UINT width, UINT height, UINT rate, UINT bitrate, bool hevc) {
        w = width;
        h = height;
        fps = rate;
        check("CoInitializeEx", CoInitializeEx(nullptr, COINIT_MULTITHREADED));
        runtime.com = true;
        check("MFStartup", MFStartup(MF_VERSION));
        runtime.mf = true;
        display(x, y);

        UINT token = 0;
        check("MFCreateDXGIDeviceManager", MFCreateDXGIDeviceManager(&token, &manager));
        check("ResetDevice", manager->ResetDevice(device.Get(), token));
        check("OpenDeviceHandle", manager->OpenDeviceHandle(&device_handle));

        MFT_REGISTER_TYPE_INFO input = {MFMediaType_Video, MFVideoFormat_NV12};
        MFT_REGISTER_TYPE_INFO encoded = {MFMediaType_Video, hevc ? MFVideoFormat_HEVC : MFVideoFormat_H264};
        Activations list;
        check("MFTEnumEx", MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            &input, &encoded, &list.items, &list.count));

        WCHAR want_vendor[16] = L"";
        swprintf_s(want_vendor, L"VEN_%04X", adapter_vendor);

        for (int pass = 0; pass < 2 && !mft; pass++) {
            for (UINT i = 0; i < list.count; i++) {
                WCHAR vendor[64] = L"";
                list.items[i]->GetString(MFT_ENUM_HARDWARE_VENDOR_ID_Attribute, vendor, 64, nullptr);
                bool vendor_match = vendor[0] && _wcsicmp(vendor, want_vendor) == 0;
                if (pass == 0 && !vendor_match) continue;
                if (pass == 1 && vendor_match) continue;

                ComPtr<IMFTransform> candidate;
                if (FAILED(list.items[i]->ActivateObject(IID_PPV_ARGS(&candidate)))) continue;
                auto reject = [&]() {
                    ComPtr<IMFShutdown> sd;
                    if (SUCCEEDED(candidate.As(&sd))) sd->Shutdown();
                };
                ComPtr<IMFAttributes> attr;
                if (FAILED(candidate->GetAttributes(&attr)) || !MFGetAttributeUINT32(attr.Get(), MF_SA_D3D11_AWARE, FALSE)) {
                    reject();
                    continue;
                }
                if (FAILED(attr->SetUINT32(MF_TRANSFORM_ASYNC_UNLOCK, TRUE))) {
                    reject();
                    continue;
                }
                (void)attr->SetUINT32(MF_LOW_LATENCY, TRUE);
                if (FAILED(candidate->ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, reinterpret_cast<ULONG_PTR>(manager.Get())))) {
                    reject();
                    continue;
                }
                list.items[i]->GetString(MFT_FRIENDLY_NAME_Attribute, mft_name, 256, nullptr);
                mft = candidate;
                break;
            }
        }
        if (!mft) check("SelectHardwareMFT", E_NOTIMPL);

        check("QI_IMFMediaEventGenerator", mft.As(&events));
        check("QI_ICodecAPI", mft.As(&api));
        low_latency_ok = set_optional(CODECAPI_AVLowLatencyMode, 1, true);
        (void)set_optional(CODECAPI_AVEncMPVDefaultBPictureCount, 0);
        (void)set_optional(CODECAPI_AVEncMPVGOPSize, 5 * fps);
        UINT vbv_bytes = std::max<UINT>(bitrate / 32, 65536);
        cbr_ok = set_optional(CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_CBR);
        (void)set_optional(CODECAPI_AVEncCommonMeanBitRate, bitrate);
        (void)set_optional(CODECAPI_AVEncCommonMaxBitRate, bitrate);
        (void)set_optional(CODECAPI_AVEncCommonBufferSize, vbv_bytes);

        for (bool compressed : {true, false}) {
            ComPtr<IMFMediaType> type;
            check("MFCreateMediaType", MFCreateMediaType(&type));
            check("SetMajorType", type->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video));
            check("SetSubtype", type->SetGUID(MF_MT_SUBTYPE, compressed ? encoded.guidSubtype : input.guidSubtype));
            check("SetFrameSize", MFSetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, w, h));
            check("SetFrameRate", MFSetAttributeRatio(type.Get(), MF_MT_FRAME_RATE, fps, 1));
            check("SetPixelAspectRatio", MFSetAttributeRatio(type.Get(), MF_MT_PIXEL_ASPECT_RATIO, 1, 1));
            check("SetInterlaceMode", type->SetUINT32(MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive));
            if (compressed) {
                check("SetAvgBitrate", type->SetUINT32(MF_MT_AVG_BITRATE, bitrate));
                check("SetOutputType", mft->SetOutputType(0, type.Get(), 0));
            } else {
                check("SetInputType", mft->SetInputType(0, type.Get(), 0));
            }
        }
        // Some MFTs reset rate-control bounds when SetOutputType applies MF_MT_AVG_BITRATE.
        (void)set_optional(CODECAPI_AVEncCommonMaxBitRate, bitrate);
        (void)set_optional(CODECAPI_AVEncCommonBufferSize, vbv_bytes);
        check("GetOutputStreamInfo", mft->GetOutputStreamInfo(0, &output));
        check("NotifyBeginStreaming", mft->ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0));
        check("NotifyStartOfStream", mft->ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0));
        wchar_t flush_env[4] = L"";
        flush_each_frame = GetEnvironmentVariableW(L"STROKESPAN_MF_FLUSH", flush_env, 4) == 1 && flush_env[0] == L'1';
        start = next = Clock::now();

        fprintf(stderr, "[video/mf] opened %s %ux%u -> %ux%u@%ufps %ubps adapter=\"%ls\" (0x%04x) mft=\"%ls\" low_latency=%d cbr=%d flush=%d\n",
            hevc ? "hevc" : "h264", src_w, src_h, w, h, fps, bitrate,
            adapter_name, adapter_vendor, mft_name, low_latency_ok ? 1 : 0, cbr_ok ? 1 : 0, flush_each_frame ? 1 : 0);
        fflush(stderr);
    }

    void blt_current() {
        current_slot = slot;
        slot = (slot + 1) % kPool;
        D3D11_VIDEO_PROCESSOR_STREAM stream{};
        stream.Enable = TRUE;
        stream.pInputSurface = in_view.Get();
        check("VideoProcessorBlt", video->VideoProcessorBlt(processor.Get(), out_views[current_slot].Get(), 0, 1, &stream));
        if (flush_each_frame) context->Flush();
    }

    bool capture(bool force) {
        ComPtr<IDXGIResource> resource;
        DXGI_OUTDUPL_FRAME_INFO info{};
        HRESULT hr = desktop->AcquireNextFrame(has_frame ? 0 : 10, &info, &resource);
        if (hr == DXGI_ERROR_WAIT_TIMEOUT) {
            if (force && has_frame) {
                DeviceLock lock(manager.Get(), device_handle);
                blt_current();
                return true;
            }
            return false;
        }
        check("AcquireNextFrame", hr);

        bool acquired = true;
        auto release = [&]() {
            if (acquired) {
                acquired = false;
                desktop->ReleaseFrame();
            }
        };
        struct Guard {
            decltype(release) &fn;
            ~Guard() { fn(); }
        } guard{release};

        if (!info.LastPresentTime.QuadPart && has_frame) {
            resource.Reset();
            release();
            if (force) {
                DeviceLock lock(manager.Get(), device_handle);
                blt_current();
                return true;
            }
            return false;
        }

        ComPtr<ID3D11Texture2D> bgra;
        check("ResourceAsTexture2D", resource.As(&bgra));
        D3D11_TEXTURE2D_DESC bd{};
        bgra->GetDesc(&bd);
        if (bd.Format != DXGI_FORMAT_B8G8R8A8_UNORM || bd.Width != src_w || bd.Height != src_h) {
            fprintf(stderr, "[video/mf] unsupported desktop surface: %ux%u fmt=%u (expected %ux%u BGRA)\n",
                bd.Width, bd.Height, (unsigned)bd.Format, src_w, src_h);
            fflush(stderr);
            check("DesktopSurfaceFormat", E_NOTIMPL);
        }

        DeviceLock lock(manager.Get(), device_handle);
        context->CopyResource(bgra_copy.Get(), bgra.Get());
        bgra.Reset();
        resource.Reset();
        release();
        has_frame = true;
        blt_current();
        return true;
    }

    void feed(bool force) {
        if (force || index % (5 * fps) == 0) {
            (void)set_optional(CODECAPI_AVEncVideoForceKeyFrame, 1);
        }
        ComPtr<IMFMediaBuffer> buf;
        check("MFCreateDXGISurfaceBuffer", MFCreateDXGISurfaceBuffer(
            __uuidof(ID3D11Texture2D), nv12_pool[current_slot].Get(), 0, FALSE, &buf));
        ComPtr<IMFSample> sample;
        check("MFCreateSample", MFCreateSample(&sample));
        check("SampleAddBuffer", sample->AddBuffer(buf.Get()));
        auto now = Clock::now();
        check("SetSampleTime", sample->SetSampleTime(
            std::chrono::duration_cast<std::chrono::nanoseconds>(now - start).count() / 100));
        check("SetSampleDuration", sample->SetSampleDuration(10000000 / fps));
        check("ProcessInput", mft->ProcessInput(0, sample.Get(), 0));
        need--;
        index++;
        auto period = std::chrono::microseconds(1000000 / fps);
        next += period;
        if (next + period < now) {
            next = now + period;
        }
    }

    int read(const BYTE **out) {
        MFT_OUTPUT_DATA_BUFFER result{};
        ComPtr<IMFSample> sample;
        if (!(output.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES)) {
            DWORD needed = std::max<DWORD>(output.cbSize, w * h * 2);
            if (!reusable_output_buf || reusable_output_cap < needed) {
                reusable_output_buf.Reset();
                reusable_output_sample.Reset();
                check("MFCreateMemoryBuffer", MFCreateMemoryBuffer(needed, &reusable_output_buf));
                check("MFCreateOutputSample", MFCreateSample(&reusable_output_sample));
                check("OutputSampleAddBuffer", reusable_output_sample->AddBuffer(reusable_output_buf.Get()));
                reusable_output_cap = needed;
            }
            check("OutputBufferResetLen", reusable_output_buf->SetCurrentLength(0));
            sample = reusable_output_sample;
            result.pSample = sample.Get();
        }
        DWORD status = 0;
        HRESULT hr = mft->ProcessOutput(0, 1, &result, &status);
        if (result.pEvents) result.pEvents->Release();
        if (result.pSample != sample.Get()) sample.Attach(result.pSample);
        if (hr == MF_E_TRANSFORM_NEED_MORE_INPUT) return 0;
        check("ProcessOutput", hr);
        if (!sample) check("MissingOutputSample", E_FAIL);
        ComPtr<IMFMediaBuffer> data;
        check("ConvertToContiguousBuffer", sample->ConvertToContiguousBuffer(&data));
        DWORD n = 0;
        BYTE *p = nullptr;
        DWORD capacity = 0;
        check("OutputBufferLock", data->Lock(&p, &capacity, &n));
        // Rust borrows this compressed buffer only until ss_release_output.
        output_sample.Attach(sample.Detach());
        locked_output.Attach(data.Detach());
        if (!p || !n || n > capacity || n > 8 * 1024 * 1024 - 17) {
            release_output();
            check("OutputLengthRange", E_FAIL);
        }
        *out = p;
        return static_cast<int>(n);
    }

    int poll(bool force, const BYTE **out) {
        // Output events may return before the transform accepts the next input.
        pending_idr |= force;
        for (int i = 0; i < 16; i++) {
            ComPtr<IMFMediaEvent> event;
            HRESULT hr = events->GetEvent(MF_EVENT_FLAG_NO_WAIT, &event);
            if (hr == MF_E_NO_EVENTS_AVAILABLE) break;
            check("GetEvent", hr);
            HRESULT status = S_OK;
            check("EventGetStatus", event->GetStatus(&status));
            check("EventStatus", status);
            MediaEventType kind = 0;
            check("EventGetType", event->GetType(&kind));
            if (kind == METransformHaveOutput) return read(out);
            if (kind == METransformNeedInput) need++;
            if (kind == MEError) check("MEError", E_FAIL);
        }
        if (need && Clock::now() >= next) {
            if (capture(pending_idr)) {
                feed(pending_idr);
                pending_idr = false;
            } else Sleep(1);
        } else {
            Sleep(1);
        }
        return 0;
    }
};

extern "C" void *ss_open(int x, int y, UINT w, UINT h, UINT fps, UINT bitrate, int hevc) {
    auto p = std::make_unique<Encoder>();
    try {
        p->open(x, y, w, h, fps, bitrate, hevc != 0);
        return p.release();
    } catch (const MfError &err) {
        p->log_error("open", err);
        return nullptr;
    } catch (...) {
        fprintf(stderr, "[video/mf] open failed: unknown exception\n");
        fflush(stderr);
        return nullptr;
    }
}

extern "C" int ss_next(void *p, int force, const BYTE **out) {
    auto *enc = static_cast<Encoder *>(p);
    try {
        return enc->poll(force != 0, out);
    } catch (const MfError &err) {
        enc->log_error("next", err);
        return -1;
    } catch (...) {
        fprintf(stderr, "[video/mf] next failed: unknown exception\n");
        fflush(stderr);
        return -1;
    }
}

extern "C" void ss_release_output(void *p) {
    static_cast<Encoder *>(p)->release_output();
}

extern "C" int ss_set_bitrate(void *p, UINT bitrate) {
    return p ? static_cast<Encoder *>(p)->set_bitrate(bitrate) : -1;
}

extern "C" void ss_close(void *p) {
    delete static_cast<Encoder *>(p);
}
