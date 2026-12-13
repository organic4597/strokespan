"""Prepare a private checkout of Microsoft's MS-PL SysVAD sample for the WDK build."""
import re
import shutil
import subprocess
import sys
from pathlib import Path

root = Path(sys.argv[1]).resolve()
revision = 'bc620750290b6bd463a8168ade5e54255ab9cac7'
if subprocess.check_output(['git','rev-parse','HEAD'],cwd=root,text=True).strip() != revision:
    raise SystemExit('Unexpected Windows-driver-samples revision')
audio = root/'audio/sysvad'
tablet = audio/'TabletAudioSample'
shutil.copyfile(Path(__file__).with_name('pcm.h'), audio/'pcm.h')

def change(path, before, after):
    src = path.read_text(encoding='utf-8')
    if src.count(before) != 1:
        raise ValueError(f'{path}: expected one match for {before}')
    path.write_text(src.replace(before,after),encoding='utf-8')

adapter = audio/'adapter.cpp'
change(adapter,'#include <sysvad.h>','#include <sysvad.h>\n#include "pcm.h"')
change(adapter,'    gPCDriverUnloadRoutine = DriverObject->DriverUnload;', '''    ntStatus = StartPcm(DriverObject);
    if (!NT_SUCCESS(ntStatus)) goto Done;
    gPCDriverUnloadRoutine = DriverObject->DriverUnload;''')
change(adapter,'    if (gPCDriverUnloadRoutine != NULL)','    StopPcm(DriverObject);\n    if (gPCDriverUnloadRoutine != NULL)')
change(adapter,'    ntStatus = InstallAllRenderFilters(DeviceObject, Irp, pAdapterCommon);\n    IF_FAILED_JUMP(ntStatus, Exit);','    // Capture-only endpoint.')
change(tablet/'minipairs.h','    &MicArray1Miniports,\n    &MicArray2Miniports,\n    &MicArray3Miniports,','')
wave = audio/'EndpointsCommon/minwavertstream.cpp'
change(wave,'VOID CMiniportWaveRTStream::WriteBytes','extern "C" void ReadStrokeSpanPcm(PUCHAR,ULONG);\nVOID CMiniportWaveRTStream::WriteBytes')
change(wave,'m_ToneGenerator.GenerateSine(m_pDmaBuffer + bufferOffset, runWrite);','ReadStrokeSpanPcm(m_pDmaBuffer + bufferOffset, runWrite);')
fmt = tablet/'micinwavtable.h'
s = fmt.read_text()
s = s[:s.index('    { // 0')] + s[s.index('    { // 7'):]
s = re.sub(r'MicInPinSupportedDeviceFormats\[[24]\].DataFormat,.*','MicInPinSupportedDeviceFormats[0].DataFormat,',s)
s = s.replace('RATE               8000','RATE               48000').replace('STREAMS             5','STREAMS             1')
assert '96000,' in s and '8000    // Min' not in s.replace('48000','')
fmt.write_text(s)
project = tablet/'TabletAudioSample.vcxproj'
project.write_text(project.read_text().replace(r'$(DDK_LIB_PATH)\portcls.lib', r'$(DDK_LIB_PATH)\wdmsec.lib;$(DDK_LIB_PATH)\portcls.lib').replace('>TabletAudioSample</TargetName>','>StrokeSpanMic</TargetName>'))
inf = tablet/'ComponentizedAudioSample.inx'
s = inf.read_text(encoding='utf-16')
def section(name):
    return s.split('['+name+']',1)[1].split('\n[',1)[0].strip()
lines = s.splitlines()
interfaces = [line for line in lines if line.startswith('AddInterface=') and 'MicIn%' in line]
assert len(interfaces)==5
out = '''[Version]
Signature="$Windows NT$"
Class=MEDIA
ClassGuid={4d36e96c-e325-11ce-bfc1-08002be10318}
Provider=%Vendor%
DriverVer=12/13/2026,0.5.0.1
CatalogFile=StrokeSpanMic.cat
PnpLockdown=1
[Manufacturer]
%Vendor%=Models,NTamd64.10.0...19041
[Models.NTamd64.10.0...19041]
%Name%=Install,Root\\StrokeSpanMic
[DestinationDirs]
CopyList=13
[SourceDisksNames]
1=%Name%
[SourceDisksFiles]
StrokeSpanMic.sys=1
[CopyList]
StrokeSpanMic.sys
[Install.NT]
Include=ks.inf,wdmaudio.inf
Needs=KS.Registration,WDMAUDIO.Registration
CopyFiles=CopyList
AddReg=Settings
[Settings]
HKR,,AssociatedFilters,,"wdmaud"
HKR,,Driver,,StrokeSpanMic.sys
HKR,Drivers,SubClasses,,"wave,mixer"
HKR,Drivers\\wave\\wdmaud.drv,Driver,,wdmaud.drv
HKR,Drivers\\mixer\\wdmaud.drv,Driver,,wdmaud.drv
HKR,Parameters,DisableBthScoBypass,0x00010001,1
HKR,Parameters,DisableUsbSideband,0x00010001,1
HKR,Parameters,DisableA2dpSideband,0x00010001,1
[Install.NT.Services]
AddService=StrokeSpanMic,2,Service
[Service]
DisplayName=%Name%
ServiceType=1
StartType=3
ErrorControl=1
ServiceBinary=%13%\\StrokeSpanMic.sys
[Install.NT.Wdf]
KmdfService=StrokeSpanMic,Wdf
[Wdf]
KmdfLibraryVersion=$KMDFVERSION$
[Install.NT.Interfaces]
'''+'\n'.join(interfaces)+'\n'
for item in ['WaveMicIn','TopologyMicIn']:
    for suffix in ['', '.AddReg']:
        name='SYSVAD.I.'+item+suffix
        out+='['+name+']\n'+section(name)+'\n'
out+='[Strings]\nVendor="StrokeSpan"\nName="StrokeSpan Microphone"\n'
for key in sorted(set(re.findall(r'%([^%\n]+)%',out))-{'Name','Vendor','13'}):
    if 'szPname' in key: out+=key+'="StrokeSpan Microphone"\n'
    else: out+=next(line for line in lines if line.partition('=')[0].strip()==key)+'\n'
for f in tablet.glob('*.inx'): f.unlink()
(tablet/'StrokeSpanMic.inx').write_text(out,encoding='utf-16')
