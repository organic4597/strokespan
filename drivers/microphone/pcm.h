#pragma once
#include <wdmsec.h>
#pragma comment(lib, "wdmsec.lib")

static KSPIN_LOCK pcmLock;
static UCHAR ring[4*1920];
static ULONG head, queued;
static BOOLEAN playing;
static ULONGLONG lastWrite;
static PDEVICE_OBJECT bridge;
static PDRIVER_DISPATCH portDispatch[IRP_MJ_MAXIMUM_FUNCTION+1];
static UNICODE_STRING linkName=RTL_CONSTANT_STRING(L"\\DosDevices\\Global\\StrokeSpanMic");
static const GUID bridgeClass={0x63487932,0xd5ac,0x47b2,{0xa2,0x50,0xfa,0xe3,0xe5,0x99,0x4e,0x10}};

static void ResetPcm(){
    queued=head=0;
    playing=FALSE;
    RtlSecureZeroMemory(ring,sizeof(ring));
}

extern "C" void ReadStrokeSpanPcm(PUCHAR dst,ULONG length){
    RtlZeroMemory(dst,length);
    KIRQL irql;
    KeAcquireSpinLock(&pcmLock,&irql);
    if(queued && KeQueryInterruptTime()-lastWrite > 1000000ULL) ResetPcm();
    if(queued>=2*1920) playing=TRUE;
    if(playing){
        ULONG take=min(length,queued);
        ULONG first=min(take,(ULONG)sizeof(ring)-head);
        RtlCopyMemory(dst,ring+head,first);
        RtlCopyMemory(dst+first,ring,take-first);
        head=(head+take)%(ULONG)sizeof(ring);
        queued-=take;
        if(!queued) playing=FALSE;
    }
    KeReleaseSpinLock(&pcmLock,irql);
}

static DRIVER_DISPATCH DispatchPcm;
static NTSTATUS DispatchPcm(PDEVICE_OBJECT device,PIRP irp){
    auto stack=IoGetCurrentIrpStackLocation(irp);
    UCHAR op=stack->MajorFunction;
    if(device!=bridge) return portDispatch[op](device,irp);
    NTSTATUS status=STATUS_INVALID_DEVICE_REQUEST;
    KIRQL irql;
    KeAcquireSpinLock(&pcmLock,&irql);
    if(op==IRP_MJ_CREATE || op==IRP_MJ_CLEANUP || op==IRP_MJ_CLOSE){
        ResetPcm();status=STATUS_SUCCESS;
    } else if(op==IRP_MJ_WRITE && stack->Parameters.Write.Length==1920 && irp->AssociatedIrp.SystemBuffer){
        ULONGLONG now=KeQueryInterruptTime();
        if(now-lastWrite>1000000ULL) ResetPcm();
        lastWrite=now;
        if(queued+1920>sizeof(ring)) {head=(head+1920)%(ULONG)sizeof(ring);queued-=1920;}
        ULONG tail=(head+queued)%(ULONG)sizeof(ring);
        ULONG first=min(1920UL,(ULONG)sizeof(ring)-tail);
        auto pcm=(PUCHAR)irp->AssociatedIrp.SystemBuffer;
        RtlCopyMemory(ring+tail,pcm,first);
        RtlCopyMemory(ring,pcm+first,1920-first);
        queued+=1920;status=STATUS_SUCCESS;
    }
    KeReleaseSpinLock(&pcmLock,irql);
    irp->IoStatus.Status=status;
    irp->IoStatus.Information=(op==IRP_MJ_WRITE && NT_SUCCESS(status))?1920:0;
    IoCompleteRequest(irp,IO_NO_INCREMENT);
    return status;
}

static NTSTATUS StartPcm(PDRIVER_OBJECT driver){
    KeInitializeSpinLock(&pcmLock);
    UNICODE_STRING name=RTL_CONSTANT_STRING(L"\\Device\\StrokeSpanMic");
    UNICODE_STRING acl=RTL_CONSTANT_STRING(L"D:P(A;;GA;;;SY)");
    NTSTATUS status=IoCreateDeviceSecure(driver,0,&name,FILE_DEVICE_UNKNOWN,FILE_DEVICE_SECURE_OPEN,TRUE,&acl,&bridgeClass,&bridge);
    if(!NT_SUCCESS(status))return status;
    bridge->Flags|=DO_BUFFERED_IO;
    status=IoCreateSymbolicLink(&linkName,&name);
    if(!NT_SUCCESS(status)){IoDeleteDevice(bridge);bridge=nullptr;return status;}
    for(ULONG i=0;i<=IRP_MJ_MAXIMUM_FUNCTION;i++){
        portDispatch[i]=driver->MajorFunction[i];
        driver->MajorFunction[i]=DispatchPcm;
    }
    bridge->Flags&=~DO_DEVICE_INITIALIZING;
    return STATUS_SUCCESS;
}

static void StopPcm(PDRIVER_OBJECT driver){
    if(!bridge)return;
    IoDeleteSymbolicLink(&linkName);
    for(ULONG i=0;i<=IRP_MJ_MAXIMUM_FUNCTION;i++)driver->MajorFunction[i]=portDispatch[i];
    IoDeleteDevice(bridge);bridge=nullptr;
}
