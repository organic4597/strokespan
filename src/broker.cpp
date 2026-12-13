#include <windows.h>
#include <winsvc.h>
#include <cstring>

// Authenticate the pipe server before sending any tablet data.
extern "C" HANDLE ss_broker(int kind) {
    SC_HANDLE manager=OpenSCManagerW(nullptr,nullptr,SC_MANAGER_CONNECT);
    if(!manager)return nullptr;
    SC_HANDLE service=OpenServiceW(manager,L"StrokeSpanBroker",SERVICE_QUERY_STATUS);
    CloseServiceHandle(manager);
    if(!service)return nullptr;
    HANDLE pipe=CreateFileW(kind==2?L"\\\\.\\pipe\\StrokeSpanDisplay":kind==1?L"\\\\.\\pipe\\StrokeSpanMic":L"\\\\.\\pipe\\StrokeSpanPen",
        GENERIC_READ|GENERIC_WRITE,0,nullptr,OPEN_EXISTING,SECURITY_SQOS_PRESENT|SECURITY_IDENTIFICATION,nullptr);
    SERVICE_STATUS_PROCESS status{};DWORD n=0,pid=0;
    bool ok=pipe!=INVALID_HANDLE_VALUE && GetNamedPipeServerProcessId(pipe,&pid) &&
        QueryServiceStatusEx(service,SC_STATUS_PROCESS_INFO,(BYTE*)&status,sizeof(status),&n) &&
        status.dwCurrentState==SERVICE_RUNNING && status.dwProcessId==pid;
    CloseServiceHandle(service);
    if(pipe==INVALID_HANDLE_VALUE)return nullptr;
    DWORD mode=PIPE_NOWAIT|PIPE_READMODE_MESSAGE;char ack[2];
    if(ok && SetNamedPipeHandleState(pipe,&mode,nullptr,nullptr)){
        for(int attempt=0;attempt<(kind==2?5000:50);attempt++){
            if(ReadFile(pipe,ack,2,&n,nullptr)&&n==2&&!memcmp(ack,"OK",2))return pipe;
            if(GetLastError()!=ERROR_NO_DATA)break;
            Sleep(1);
        }
    }
    CloseHandle(pipe);return nullptr;
}
