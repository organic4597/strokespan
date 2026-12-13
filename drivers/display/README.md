# StrokeSpan indirect display driver preparation

Source: Microsoft Windows-driver-samples, revision `bc620750290b6bd463a8168ade5e54255ab9cac7`, `video/IndirectDisplay/IddSampleDriver`. The upstream MIT license is in `LICENSE.upstream`. The script downloads the GitHub codeload archive and checks its SHA-256 before extracting the sample; `strokespan-idd.patch` is applied with Git. No upstream project sources are vendored.

On Windows, use a developer shell with Git, tar, Visual Studio C++ MSBuild, the Windows SDK and matching WDK installed:

```powershell
.\build.ps1 -OutputDir C:\path\to\empty-output
```

The x64 Release build expects `StrokeSpanDisplay.inf`, `StrokeSpanDisplay.dll`, and `StrokeSpanDisplay.cat` in the output directory. Existing files with those names are not overwritten. Signing and installation are separate steps and are not performed here. The catalog and driver require suitable signing before deployment. The INF uses `Root\StrokeSpanDisplay`; the Windows Display setup class GUID is intentionally retained. The device and UMDF service names differ from the sample. One EDID-less monitor exposes 2388x1668 (preferred), 2732x2048 and 2048x1536, all at 60 Hz. The original swapchain implementation remains unchanged and does not implement a transport.

This preparation has not been verified with a Windows WDK build or on a device. The upstream sample is illustrative, not a production-ready streaming driver.
