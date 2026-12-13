#pragma once
#include <swdevice.h>
#include <setupapi.h>
#include <newdev.h>
#include <memory>
#pragma comment(lib,"swdevice.lib")
#pragma comment(lib,"setupapi.lib")
#pragma comment(lib,"newdev.lib")

// Handle lifetime is the ownership boundary. Never enumerate or uninstall by HWID.
struct Device {
    HSWDEVICE handle=nullptr;
    HANDLE ready=CreateEventW(nullptr,TRUE,FALSE,nullptr);
    HRESULT result=E_FAIL;
    std::wstring instance;
    ~Device(){ if(handle)SwDeviceClose(handle); if(ready)CloseHandle(ready); }
    static void CALLBACK created(HSWDEVICE,HRESULT hr,PVOID context,PCWSTR id){
        auto self=static_cast<Device*>(context);
        self->result=hr;
        if(id)self->instance=id;
        SetEvent(self->ready);
    }
    bool start(const std::wstring& root,const std::wstring& feature){
        auto name=L"StrokeSpan"+feature;
        auto path=root+L"Drivers\\"+feature+L"\\"+name+L".inf";
        if(GetFileAttributesW(path.c_str())==INVALID_FILE_ATTRIBUTES)return GetLastError()==ERROR_FILE_NOT_FOUND||GetLastError()==ERROR_PATH_NOT_FOUND;
        auto ids=L"Root\\"+name;ids.push_back(0);
        SW_DEVICE_CREATE_INFO info{};
        info.cbSize=sizeof(info);info.pszInstanceId=name.c_str();info.pszzHardwareIds=ids.c_str();
        info.pszDeviceDescription=name.c_str();info.CapabilityFlags=SWDeviceCapabilitiesDriverRequired|SWDeviceCapabilitiesSilentInstall;
        if(!ready || FAILED(SwDeviceCreate(L"StrokeSpan",L"HTREE\\ROOT\\0",&info,0,nullptr,created,this,&handle)))return false;
        // A lost callback must not wedge the service start; the SCM gives us 30s.
        if(WaitForSingleObject(ready,30000)!=WAIT_OBJECT_0||FAILED(result)||instance.empty())return false;
        HDEVINFO list=SetupDiCreateDeviceInfoList(nullptr,nullptr);
        if(list==INVALID_HANDLE_VALUE)return false;
        SP_DEVINFO_DATA device{sizeof(device)};
        SP_DEVINSTALL_PARAMS_W params{sizeof(params)};
        SP_DRVINFO_DATA_W driver{sizeof(driver)};
        BOOL reboot=FALSE;
        bool ok=SetupDiOpenDeviceInfoW(list,instance.c_str(),nullptr,0,&device) &&
            SetupDiGetDeviceInstallParamsW(list,&device,&params);
        params.Flags|=DI_ENUMSINGLEINF|DI_QUIETINSTALL;
        ok=ok && wcscpy_s(params.DriverPath,path.c_str())==0 &&
            SetupDiSetDeviceInstallParamsW(list,&device,&params) &&
            SetupDiBuildDriverInfoList(list,&device,SPDIT_COMPATDRIVER) &&
            SetupDiEnumDriverInfoW(list,&device,SPDIT_COMPATDRIVER,0,&driver);
        if(ok){
            // First-time audio driver installs commonly request a reboot; treat
            // ERROR_SUCCESS_REBOOT_REQUIRED (or *NeedReboot == TRUE) as success
            // so the broker keeps the software device handle alive.
            BOOL installed=DiInstallDevice(nullptr,list,&device,&driver,0,&reboot);
            ok=(installed!=FALSE) || GetLastError()==ERROR_SUCCESS_REBOOT_REQUIRED;
        }
        SetupDiDestroyDeviceInfoList(list);
        return ok;
    }
};
