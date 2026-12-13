#include <ntddk.h>
#include <wdf.h>
#include <vhf.h>
#include <wdmsec.h>

DRIVER_INITIALIZE DriverEntry;
EVT_WDF_DRIVER_DEVICE_ADD AddPen;
EVT_WDF_IO_QUEUE_IO_WRITE WritePen;
EVT_WDF_FILE_CLEANUP ReleasePen;
EVT_WDF_OBJECT_CONTEXT_CLEANUP CleanupPen;

typedef struct { VHFHANDLE hid; } PEN_CONTEXT;
WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(PEN_CONTEXT, PenContext)

// Report 1: tip/in-range/invert/eraser, X/Y, pressure, X/Y tilt.
static UCHAR descriptor[]={
  0x05,0x0d,0x09,0x02,0xa1,0x01,0x85,0x01,0x09,0x20,0xa1,0x00,
  0x09,0x42,0x09,0x32,0x09,0x3c,0x09,0x45,0x15,0,0x25,1,0x75,1,0x95,4,0x81,2,
  0x75,4,0x95,1,0x81,3,
  0x05,1,0x09,0x30,0x09,0x31,0x16,0,0,0x26,0xff,0x7f,0x75,16,0x95,2,0x81,2,
  0x05,0x0d,0x09,0x30,0x26,0,4,0x95,1,0x81,2,
  0x09,0x3d,0x09,0x3e,0x15,0xa6,0x25,90,0x75,8,0x95,2,0x81,2,0xc0,0xc0
};
static NTSTATUS Submit(WDFDEVICE dev,PUCHAR data){
    HID_XFER_PACKET report={data,10,1};
    VHFHANDLE hid=PenContext(dev)->hid;
    if(!hid)return STATUS_DEVICE_NOT_READY;
    return VhfReadReportSubmit(hid,&report);
}
void WritePen(WDFQUEUE queue,WDFREQUEST request,size_t length){
    PUCHAR p=NULL;
    NTSTATUS status=STATUS_INVALID_PARAMETER;
    if(length==10 && NT_SUCCESS(WdfRequestRetrieveInputBuffer(request,10,(PVOID*)&p,NULL)) &&
       p[0]==1 && !(p[1]&0xf0) && (!(p[1]&9)||(p[1]&2)) && !(p[3]&128) && !(p[5]&128) &&
       (p[6]+256*p[7])<=1024 && (CHAR)p[8]>=-90 && (CHAR)p[8]<=90 && (CHAR)p[9]>=-90 && (CHAR)p[9]<=90){
        status=Submit(WdfIoQueueGetDevice(queue),p);
    }
    WdfRequestCompleteWithInformation(request,status,NT_SUCCESS(status)?10:0);
}
void ReleasePen(WDFFILEOBJECT file){
    UCHAR neutral[10]={1};
    Submit(WdfFileObjectGetDevice(file),neutral);
}
void CleanupPen(WDFOBJECT obj){
    VHFHANDLE hid=PenContext(obj)->hid;
    if(hid)VhfDelete(hid,TRUE);
}
NTSTATUS AddPen(WDFDRIVER driver,PWDFDEVICE_INIT init){
    UNREFERENCED_PARAMETER(driver);
    DECLARE_CONST_UNICODE_STRING(name,L"\\Device\\StrokeSpanPen");
    DECLARE_CONST_UNICODE_STRING(link,L"\\DosDevices\\Global\\StrokeSpanPen");
    DECLARE_CONST_UNICODE_STRING(acl,L"D:P(A;;GA;;;SY)");
    NTSTATUS status=WdfDeviceInitAssignName(init,&name);
    if(!NT_SUCCESS(status))return status;
    status=WdfDeviceInitAssignSDDLString(init,&acl);
    if(!NT_SUCCESS(status))return status;
    WdfDeviceInitSetExclusive(init,TRUE);
    WdfDeviceInitSetIoType(init,WdfDeviceIoBuffered);
    WDF_FILEOBJECT_CONFIG fc;
    WDF_FILEOBJECT_CONFIG_INIT(&fc,WDF_NO_EVENT_CALLBACK,WDF_NO_EVENT_CALLBACK,ReleasePen);
    WdfDeviceInitSetFileObjectConfig(init,&fc,WDF_NO_OBJECT_ATTRIBUTES);
    WDF_OBJECT_ATTRIBUTES attr;
    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attr,PEN_CONTEXT);
    attr.ExecutionLevel=WdfExecutionLevelPassive;
    attr.EvtCleanupCallback=CleanupPen;
    WDFDEVICE dev;
    status=WdfDeviceCreate(&init,&attr,&dev);
    if(!NT_SUCCESS(status))return status;
    VHF_CONFIG cfg;
    VHF_CONFIG_INIT(&cfg,WdfDeviceWdmGetDeviceObject(dev),sizeof(descriptor),descriptor);
    status=VhfCreate(&cfg,&PenContext(dev)->hid);
    if(!NT_SUCCESS(status))return status;
    status=VhfStart(PenContext(dev)->hid);
    if(!NT_SUCCESS(status))return status;
    WDF_IO_QUEUE_CONFIG q;
    WDF_IO_QUEUE_CONFIG_INIT_DEFAULT_QUEUE(&q,WdfIoQueueDispatchSequential);
    q.EvtIoWrite=WritePen;
    status=WdfIoQueueCreate(dev,&q,WDF_NO_OBJECT_ATTRIBUTES,NULL);
    if(!NT_SUCCESS(status))return status;
    return WdfDeviceCreateSymbolicLink(dev,&link);
}
NTSTATUS DriverEntry(PDRIVER_OBJECT obj,PUNICODE_STRING path){
    WDF_DRIVER_CONFIG cfg;
    WDF_DRIVER_CONFIG_INIT(&cfg,AddPen);
    return WdfDriverCreate(obj,path,WDF_NO_OBJECT_ATTRIBUTES,&cfg,WDF_NO_HANDLE);
}
