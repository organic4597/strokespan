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
#include <vector>
#include <memory>
#include <chrono>
using Microsoft::WRL::ComPtr;
using Clock = std::chrono::steady_clock;

static void check(HRESULT hr) { if (FAILED(hr)) throw hr; }
struct Runtime {
    bool com=false, mf=false;
    ~Runtime(){ if(mf) MFShutdown(); if(com) CoUninitialize(); }
};
struct Activations {
    IMFActivate **items=nullptr;
    UINT32 count=0;
    ~Activations(){ for(UINT32 i=0;i<count;i++) items[i]->Release(); CoTaskMemFree(items); }
};
struct Encoder {
    Runtime runtime;
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> context;
    ComPtr<ID3D11VideoContext> video;
    ComPtr<ID3D11VideoDevice> vd;
    ComPtr<IDXGIOutputDuplication> desktop;
    ComPtr<ID3D11VideoProcessorEnumerator> modes;
    ComPtr<ID3D11VideoProcessor> processor;
    ComPtr<IMFDXGIDeviceManager> manager;
    ComPtr<IMFTransform> mft;
    ComPtr<IMFMediaEventGenerator> events;
    ComPtr<ICodecAPI> api;
    ComPtr<ID3D11Texture2D> last;
    MFT_OUTPUT_STREAM_INFO output{};
    UINT w,h,fps,need=0;
    UINT64 index=0;
    Clock::time_point start=Clock::now(),next=start;
    std::vector<BYTE> bytes;

    ~Encoder(){ if(mft){mft->ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH,0); mft->ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING,0); IMFShutdown *shutdown=nullptr; if(SUCCEEDED(mft->QueryInterface(IID_PPV_ARGS(&shutdown)))){shutdown->Shutdown();shutdown->Release();}} }

    void display(int x,int y){
        ComPtr<IDXGIFactory1> factory;
        check(CreateDXGIFactory1(IID_PPV_ARGS(&factory)));
        for(UINT a=0;;a++){
            ComPtr<IDXGIAdapter1> adapter;
            check(factory->EnumAdapters1(a,&adapter));
            for(UINT i=0;;i++){
                ComPtr<IDXGIOutput> out;
                HRESULT hr=adapter->EnumOutputs(i,&out);
                if(hr==DXGI_ERROR_NOT_FOUND) break;
                check(hr);
                DXGI_OUTPUT_DESC desc{};
                check(out->GetDesc(&desc));
                if(!desc.AttachedToDesktop || desc.DesktopCoordinates.left!=x || desc.DesktopCoordinates.top!=y) continue;
                if(desc.Rotation!=DXGI_MODE_ROTATION_IDENTITY) throw E_NOTIMPL;
                check(D3D11CreateDevice(adapter.Get(),D3D_DRIVER_TYPE_UNKNOWN,nullptr,
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT|D3D11_CREATE_DEVICE_VIDEO_SUPPORT,nullptr,0,D3D11_SDK_VERSION,&device,nullptr,&context));
                ComPtr<ID3D10Multithread> lock;
                check(context.As(&lock)); lock->SetMultithreadProtected(TRUE);
                ComPtr<IDXGIOutput1> source; check(out.As(&source));
                check(source->DuplicateOutput(device.Get(),&desktop));
                check(context.As(&video)); check(device.As(&vd));
                D3D11_VIDEO_PROCESSOR_CONTENT_DESC c{};
                c.InputFrameFormat=D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE;
                c.InputWidth=desc.DesktopCoordinates.right-x; c.InputHeight=desc.DesktopCoordinates.bottom-y;
                c.OutputWidth=w; c.OutputHeight=h; c.InputFrameRate=c.OutputFrameRate={fps,1};
                c.Usage=D3D11_VIDEO_USAGE_PLAYBACK_NORMAL;
                check(vd->CreateVideoProcessorEnumerator(&c,&modes));
                check(vd->CreateVideoProcessor(modes.Get(),0,&processor));
                video->VideoProcessorSetStreamAutoProcessingMode(processor.Get(),0,FALSE);
                return;
            }
        }
    }
    void set(const GUID& key,ULONG value,bool boolean=false){
        VARIANT v{};
        if(boolean){v.vt=VT_BOOL;v.boolVal=value?VARIANT_TRUE:VARIANT_FALSE;}
        else {v.vt=VT_UI4;v.ulVal=value;}
        if(api->IsSupported(&key)==S_OK) check(api->SetValue(&key,&v));
    }
    bool set_optional(const GUID& key,ULONG value){
        VARIANT v{};v.vt=VT_UI4;v.ulVal=value;
        if(api->IsSupported(&key)!=S_OK) return false;
        return SUCCEEDED(api->SetValue(&key,&v));
    }
    void open(int x,int y,UINT width,UINT height,UINT rate,UINT bitrate,bool hevc){
        w=width;h=height;fps=rate;
        check(CoInitializeEx(nullptr,COINIT_MULTITHREADED)); runtime.com=true;
        check(MFStartup(MF_VERSION));runtime.mf=true;
        display(x,y);
        UINT token=0;
        check(MFCreateDXGIDeviceManager(&token,&manager)); check(manager->ResetDevice(device.Get(),token));
        MFT_REGISTER_TYPE_INFO input={MFMediaType_Video,MFVideoFormat_NV12};
        MFT_REGISTER_TYPE_INFO encoded={MFMediaType_Video,hevc?MFVideoFormat_HEVC:MFVideoFormat_H264};
        Activations list;
        check(MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER,MFT_ENUM_FLAG_HARDWARE|MFT_ENUM_FLAG_SORTANDFILTER,&input,&encoded,&list.items,&list.count));
        for(UINT i=0;i<list.count;i++){
            ComPtr<IMFTransform> candidate;
            if(FAILED(list.items[i]->ActivateObject(IID_PPV_ARGS(&candidate)))) continue;
            ComPtr<IMFAttributes> attr;
            if(FAILED(candidate->GetAttributes(&attr)) || !MFGetAttributeUINT32(attr.Get(),MF_SA_D3D11_AWARE,FALSE)) continue;
            if(FAILED(attr->SetUINT32(MF_TRANSFORM_ASYNC_UNLOCK,TRUE))) continue;
            if(FAILED(candidate->ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER,reinterpret_cast<ULONG_PTR>(manager.Get())))) continue;
            mft=candidate; break;
        }
        if(!mft) throw E_NOTIMPL;
        check(mft.As(&events));check(mft.As(&api));
        set(CODECAPI_AVLowLatencyMode,1,true);set(CODECAPI_AVEncMPVDefaultBPictureCount,0);set(CODECAPI_AVEncMPVGOPSize,2*fps);
        for(bool compressed:{true,false}){
            ComPtr<IMFMediaType> type;check(MFCreateMediaType(&type));
            check(type->SetGUID(MF_MT_MAJOR_TYPE,MFMediaType_Video));
            check(type->SetGUID(MF_MT_SUBTYPE,compressed?encoded.guidSubtype:input.guidSubtype));
            check(MFSetAttributeSize(type.Get(),MF_MT_FRAME_SIZE,w,h));
            check(MFSetAttributeRatio(type.Get(),MF_MT_FRAME_RATE,fps,1));
            check(MFSetAttributeRatio(type.Get(),MF_MT_PIXEL_ASPECT_RATIO,1,1));
            check(type->SetUINT32(MF_MT_INTERLACE_MODE,MFVideoInterlace_Progressive));
            if(compressed){check(type->SetUINT32(MF_MT_AVG_BITRATE,bitrate));check(mft->SetOutputType(0,type.Get(),0));}
            else check(mft->SetInputType(0,type.Get(),0));
        }
        check(mft->GetOutputStreamInfo(0,&output));
        check(mft->ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,0));
        check(mft->ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM,0));
        start=next=Clock::now();
    }
    bool capture(bool force){
        ComPtr<IDXGIResource> resource;
        DXGI_OUTDUPL_FRAME_INFO info{};
        HRESULT hr=desktop->AcquireNextFrame(10,&info,&resource);
        if(hr==DXGI_ERROR_WAIT_TIMEOUT) return force && last;
        check(hr);
        struct Release { IDXGIOutputDuplication *d; ~Release(){d->ReleaseFrame();} } guard{desktop.Get()};
        if(!info.LastPresentTime.QuadPart && last) return force;
        ComPtr<ID3D11Texture2D> bgra; check(resource.As(&bgra));
        D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC id{};id.ViewDimension=D3D11_VPIV_DIMENSION_TEXTURE2D;
        ComPtr<ID3D11VideoProcessorInputView> in;
        check(vd->CreateVideoProcessorInputView(bgra.Get(),modes.Get(),&id,&in));
        D3D11_TEXTURE2D_DESC td{};td.Width=w;td.Height=h;td.MipLevels=td.ArraySize=td.SampleDesc.Count=1;
        td.Format=DXGI_FORMAT_NV12;td.BindFlags=D3D11_BIND_RENDER_TARGET;
        ComPtr<ID3D11Texture2D> nv12;check(device->CreateTexture2D(&td,nullptr,&nv12));
        D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC od{};od.ViewDimension=D3D11_VPOV_DIMENSION_TEXTURE2D;
        ComPtr<ID3D11VideoProcessorOutputView> out;
        check(vd->CreateVideoProcessorOutputView(nv12.Get(),modes.Get(),&od,&out));
        D3D11_VIDEO_PROCESSOR_STREAM stream{};stream.Enable=TRUE;stream.pInputSurface=in.Get();
        check(video->VideoProcessorBlt(processor.Get(),out.Get(),0,1,&stream));
        last=nv12;return true;
    }
    void feed(bool force){
        if(force || index%(2*fps)==0) set(CODECAPI_AVEncVideoForceKeyFrame,1);
        ComPtr<IMFMediaBuffer> buf;
        check(MFCreateDXGISurfaceBuffer(__uuidof(ID3D11Texture2D),last.Get(),0,FALSE,&buf));
        ComPtr<IMFSample> sample;check(MFCreateSample(&sample));check(sample->AddBuffer(buf.Get()));
        auto now=Clock::now();
        check(sample->SetSampleTime(std::chrono::duration_cast<std::chrono::nanoseconds>(now-start).count()/100));
        check(sample->SetSampleDuration(10000000/fps));
        check(mft->ProcessInput(0,sample.Get(),0));need--;index++;
        next=now+std::chrono::microseconds(1000000/fps);
    }
    int read(const BYTE **out){
        MFT_OUTPUT_DATA_BUFFER result{};
        ComPtr<IMFSample> sample;
        if(!(output.dwFlags&MFT_OUTPUT_STREAM_PROVIDES_SAMPLES)){
            ComPtr<IMFMediaBuffer> buf;
            check(MFCreateMemoryBuffer(std::max<DWORD>(output.cbSize,w*h*2),&buf));
            check(MFCreateSample(&sample));check(sample->AddBuffer(buf.Get()));result.pSample=sample.Get();
        }
        DWORD status=0; HRESULT hr=mft->ProcessOutput(0,1,&result,&status);
        if(result.pEvents)result.pEvents->Release();
        if(result.pSample!=sample.Get())sample.Attach(result.pSample);
        if(hr==MF_E_TRANSFORM_NEED_MORE_INPUT)return 0;
        check(hr);if(!sample)throw E_FAIL;
        ComPtr<IMFMediaBuffer> data;check(sample->ConvertToContiguousBuffer(&data));
        DWORD n=0;check(data->GetCurrentLength(&n));if(!n||n>8*1024*1024)throw E_FAIL;
        bytes.resize(n);BYTE *p=nullptr;check(data->Lock(&p,nullptr,nullptr));
        memcpy(bytes.data(),p,n);data->Unlock();*out=bytes.data();return static_cast<int>(n);
    }
    int poll(bool force,const BYTE **out){
        for(int i=0;i<16;i++){
            ComPtr<IMFMediaEvent> event;
            HRESULT hr=events->GetEvent(MF_EVENT_FLAG_NO_WAIT,&event);
            if(hr==MF_E_NO_EVENTS_AVAILABLE)break;
            check(hr);HRESULT status;check(event->GetStatus(&status));check(status);
            MediaEventType kind;check(event->GetType(&kind));
            if(kind==METransformHaveOutput)return read(out);
            if(kind==METransformNeedInput)need++;
            if(kind==MEError)throw E_FAIL;
        }
        if(need && Clock::now()>=next){if(capture(force))feed(force);}
        else Sleep(1);
        return 0;
    }
    int set_bitrate(UINT bitrate){ return set_optional(CODECAPI_AVEncCommonMeanBitRate, bitrate) ? 0 : -1; }
};
extern "C" void *ss_open(int x,int y,UINT w,UINT h,UINT fps,UINT bitrate,int hevc){
    try {auto p=std::make_unique<Encoder>();p->open(x,y,w,h,fps,bitrate,hevc!=0);return p.release();}catch(...){return nullptr;}
}
extern "C" int ss_next(void *p,int force,const BYTE **out){try{return static_cast<Encoder*>(p)->poll(force!=0,out);}catch(...){return -1;}}
extern "C" int ss_set_bitrate(void *p,UINT bitrate){return p ? static_cast<Encoder*>(p)->set_bitrate(bitrate) : -1;}
extern "C" void ss_close(void *p){delete static_cast<Encoder*>(p);}
