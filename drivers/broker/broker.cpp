#define UNICODE
#define _UNICODE
#include <windows.h>
#include <sddl.h>
#include <string>
#include <thread>
#include "devices.h"

static SERVICE_STATUS_HANDLE service;
static HANDLE stopping;
static SERVICE_STATUS state={SERVICE_WIN32_OWN_PROCESS,SERVICE_START_PENDING};
static void publish(DWORD value){
    state.dwCurrentState=value;
    state.dwControlsAccepted=value==SERVICE_RUNNING?SERVICE_ACCEPT_STOP:0;
    SetServiceStatus(service,&state);
}
static void WINAPI control(DWORD code){
    if(code==SERVICE_CONTROL_STOP){publish(SERVICE_STOP_PENDING);SetEvent(stopping);}
}
static bool host(HANDLE pipe,DWORD& session){
    ULONG pid=0;
    if(!GetNamedPipeClientProcessId(pipe,&pid)||!ProcessIdToSessionId(pid,&session)||session!=WTSGetActiveConsoleSessionId())return false;
    HANDLE client=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,FALSE,pid);
    if(!client)return false;
    wchar_t path[32768],self[32768];DWORD n=32768;
    bool ok=QueryFullProcessImageNameW(client,0,path,&n)&&GetModuleFileNameW(nullptr,self,32768);
    CloseHandle(client);
    if(!ok)return false;
    std::wstring folder(self);
    auto expected=folder.substr(0,folder.rfind(L'\\')+1)+L"pencil-display.exe";
    return _wcsicmp(expected.c_str(),path)==0;
}
static void log_event(const std::wstring& message){
    HANDLE source=RegisterEventSourceW(nullptr,L"StrokeSpanBroker");
    if(!source)return;
    LPCWSTR strings[1]={message.c_str()};
    ReportEventW(source,EVENTLOG_ERROR_TYPE,0,1,nullptr,1,0,strings,nullptr);
    DeregisterEventSource(source);
}
static void channel(const wchar_t* name,const wchar_t* device,DWORD size){
    PSECURITY_DESCRIPTOR sd=nullptr;
    if(!ConvertStringSecurityDescriptorToSecurityDescriptorW(L"D:P(A;;GA;;;SY)(A;;GRGW;;;IU)",SDDL_REVISION_1,&sd,nullptr)){
        log_event(std::wstring(L"StrokeSpanBroker failed to build pipe ACL for ")+name+L" (err="+std::to_wstring(GetLastError())+L")");
        return;
    }
    SECURITY_ATTRIBUTES acl={sizeof(acl),sd,FALSE};
    HANDLE pipe=INVALID_HANDLE_VALUE;
    DWORD last_error=ERROR_SUCCESS;
    for(int attempt=0; attempt<5; ++attempt){
        pipe=CreateNamedPipeW(name,PIPE_ACCESS_DUPLEX|FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_MESSAGE|PIPE_READMODE_MESSAGE|PIPE_NOWAIT|PIPE_REJECT_REMOTE_CLIENTS,1,16,8192,0,&acl);
        if(pipe!=INVALID_HANDLE_VALUE)break;
        last_error=GetLastError();
        if(WaitForSingleObject(stopping,200)!=WAIT_TIMEOUT)break;
    }
    LocalFree(sd);
    if(pipe==INVALID_HANDLE_VALUE){
        log_event(std::wstring(L"StrokeSpanBroker failed to create pipe ")+name+L" after retries (err="+std::to_wstring(last_error)+L")");
        return;
    }
    while(WaitForSingleObject(stopping,10)==WAIT_TIMEOUT){
        if(!ConnectNamedPipe(pipe,nullptr)){
            auto e=GetLastError();
            if(e==ERROR_NO_DATA) DisconnectNamedPipe(pipe);
            if(e!=ERROR_PIPE_CONNECTED)continue;
        }
        DWORD session=0;
        if(!host(pipe,session)){DisconnectNamedPipe(pipe);continue;}
        if(!size){
            Device display;
            DWORD count=0;
            if(display.start(device,L"Display") && display.handle && WriteFile(pipe,"OK",2,&count,nullptr) && count==2){
                while(WaitForSingleObject(stopping,100)==WAIT_TIMEOUT && session==WTSGetActiveConsoleSessionId() &&
                    PeekNamedPipe(pipe,nullptr,0,nullptr,&count,nullptr) && count==0){}
            }
            DisconnectNamedPipe(pipe);
            continue;
        }
        HANDLE target=CreateFileW(device,GENERIC_WRITE,0,nullptr,OPEN_EXISTING,0,nullptr);
        if(target==INVALID_HANDLE_VALUE){DisconnectNamedPipe(pipe);continue;}
        DWORD n=0; BYTE payload[1920];
        if(WriteFile(pipe,"OK",2,&n,nullptr)&&n==2){
            while(WaitForSingleObject(stopping,1)==WAIT_TIMEOUT && session==WTSGetActiveConsoleSessionId()){
                if(!ReadFile(pipe,payload,size,&n,nullptr)){
                    if(GetLastError()==ERROR_NO_DATA)continue;
                    break;
                }
                if(n!=size || !WriteFile(target,payload,size,&n,nullptr)||n!=size)break;
            }
        }
        SecureZeroMemory(payload,sizeof(payload));
        CloseHandle(target);DisconnectNamedPipe(pipe);
    }
    CloseHandle(pipe);
}
static void WINAPI run(DWORD,LPWSTR*){
    stopping=CreateEventW(nullptr,TRUE,FALSE,nullptr);
    service=RegisterServiceCtrlHandlerW(L"StrokeSpanBroker",control);
    if(!stopping||!service)return;
    state.dwWaitHint=90000;
    publish(SERVICE_START_PENDING);
    wchar_t path[32768];
    DWORD length=GetModuleFileNameW(nullptr,path,32768);
    if(!length || length>=32768){state.dwWin32ExitCode=ERROR_BAD_PATHNAME;publish(SERVICE_STOPPED);return;}
    std::wstring folder(path);
    folder.resize(folder.rfind(L'\\')+1);
    auto devices=std::make_unique<Device[]>(2);
    // Optional devices install independently: a channel that never acknowledges is
    // how the host hides that feature, so one failure must not stop the others.
    devices[0].start(folder,L"Mic");
    devices[1].start(folder,L"Pen");
    std::thread display(channel,L"\\\\.\\pipe\\StrokeSpanDisplay",folder.c_str(),0);
    std::thread mic(channel,L"\\\\.\\pipe\\StrokeSpanMic",L"\\\\.\\StrokeSpanMic",1920);
    std::thread pen(channel,L"\\\\.\\pipe\\StrokeSpanPen",L"\\\\.\\StrokeSpanPen",10);
    publish(SERVICE_RUNNING);
    WaitForSingleObject(stopping,INFINITE);display.join();mic.join();pen.join();devices.reset();
    publish(SERVICE_STOPPED);CloseHandle(stopping);
}
int wmain(){
    wchar_t name[]=L"StrokeSpanBroker";
    SERVICE_TABLE_ENTRYW table[]={{name,run},{nullptr,nullptr}};
    return StartServiceCtrlDispatcherW(table)?0:1;
}
