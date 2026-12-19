#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <VideoToolbox/VideoToolbox.h>
#include <dlfcn.h>

API_AVAILABLE(macos(12.3))
@interface SSVideo : NSObject<SCStreamOutput,SCStreamDelegate>
@property SCStream *stream;
@property VTCompressionSessionRef encoder;
@property dispatch_semaphore_t ready;
@property id pending;
@property id last;
@property NSData *output;
@property BOOL failed;
@property BOOL hevc;
@end

@implementation SSVideo
- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    self.failed = YES;
    dispatch_semaphore_signal(self.ready);
}
- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
    if (type != SCStreamOutputTypeScreen || !CMSampleBufferGetImageBuffer(sample)) return;
    NSArray *attachments = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample, false);
    static NSString *key;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        // Cargo does not propagate weak framework linker flags to downstream tests.
        void **symbol = dlsym(RTLD_DEFAULT, "SCStreamFrameInfoStatus");
        if (symbol) key = (__bridge NSString *)*symbol;
    });
    if (!key) { self.failed = YES; return; }
    NSNumber *status = [attachments.firstObject objectForKey:key];
    if (!status || status.integerValue != SCFrameStatusComplete) return;
    @synchronized(self) {
        BOOL signal = !self.pending;
        self.pending = (__bridge id)sample;
        if (signal) dispatch_semaphore_signal(self.ready);
    }
}
- (void)dealloc {
    if (_encoder) { VTCompressionSessionInvalidate(_encoder); CFRelease(_encoder); }
}
@end

static NSData *annexB(CMSampleBufferRef sample, BOOL hevc) {
    CMFormatDescriptionRef fmt = CMSampleBufferGetFormatDescription(sample);
    CMBlockBufferRef block = CMSampleBufferGetDataBuffer(sample);
    if (!fmt || !block) return nil;
    NSMutableData *data = [NSMutableData data];
    const uint8_t prefix[] = {0,0,0,1};
    NSArray *attachments = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample, false);
    if (![[attachments.firstObject objectForKey:(__bridge NSString *)kCMSampleAttachmentKey_NotSync] boolValue]) {
        for (int i=0; i<(hevc ? 3 : 2); ++i) {
            const uint8_t *p = NULL;
            size_t size = 0;
            int header = 0;
            OSStatus err = hevc ? CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(fmt,i,&p,&size,NULL,&header)
                                : CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fmt,i,&p,&size,NULL,&header);
            if (err || header != 4 || !size) return nil;
            [data appendBytes:prefix length:4];
            [data appendBytes:p length:size];
        }
    }
    size_t n = CMBlockBufferGetDataLength(block), pos = data.length;
    if (!n || n > 8*1024*1024) return nil;
    [data increaseLengthBy:n];
    uint8_t *bytes = data.mutableBytes;
    if (CMBlockBufferCopyDataBytes(block,0,n,bytes+pos)) return nil;
    while (pos < data.length) {
        if (data.length-pos < 4) return nil;
        uint32_t size;
        memcpy(&size,bytes+pos,4);
        size = CFSwapInt32BigToHost(size);
        if (!size || size > data.length-pos-4) return nil;
        memcpy(bytes+pos,prefix,4);
        pos += 4+size;
    }
    return data;
}

void *ss_open(unsigned screen, int x,int y,unsigned w,unsigned h,unsigned fps,unsigned bitrate,int hevc) {
    @autoreleasepool {
        if (@available(macOS 12.3,*)) {
            if (!CGPreflightScreenCaptureAccess()) return NULL;
            dispatch_semaphore_t done = dispatch_semaphore_create(0);
            __block SCDisplay *display = nil;
            [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES
                completionHandler:^(SCShareableContent *content,NSError *error) {
                    for (SCDisplay *item in content.displays) {
                        CGRect bounds = CGDisplayBounds(item.displayID);
                        if ((!screen || item.displayID == screen) && lround(bounds.origin.x)==x && lround(bounds.origin.y)==y) {display=item;break;}
                    }
                    dispatch_semaphore_signal(done);
                }];
            if (dispatch_semaphore_wait(done,dispatch_time(DISPATCH_TIME_NOW,2*NSEC_PER_SEC)) || !display) return NULL;
            SSVideo *ctx = [SSVideo new];
            ctx.ready = dispatch_semaphore_create(0);
            ctx.hevc = hevc;
            VTCompressionSessionRef encoder = NULL;
            NSDictionary *spec = @{
                (__bridge NSString *)kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder:@YES,
                (__bridge NSString *)kVTVideoEncoderSpecification_EnableLowLatencyRateControl:@YES};
            OSStatus created = VTCompressionSessionCreate(NULL,w,h,hevc?kCMVideoCodecType_HEVC:kCMVideoCodecType_H264,
                (__bridge CFDictionaryRef)spec,NULL,NULL,NULL,NULL,&encoder);
            if (created) {
                spec = @{(__bridge NSString *)kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder:@YES};
                created = VTCompressionSessionCreate(NULL,w,h,hevc?kCMVideoCodecType_HEVC:kCMVideoCodecType_H264,
                    (__bridge CFDictionaryRef)spec,NULL,NULL,NULL,NULL,&encoder);
            }
            if (created) return NULL;
            ctx.encoder = encoder;
            NSDictionary *props = @{
                (__bridge NSString *)kVTCompressionPropertyKey_RealTime:@YES,
                (__bridge NSString *)kVTCompressionPropertyKey_AllowFrameReordering:@NO,
                (__bridge NSString *)kVTCompressionPropertyKey_AverageBitRate:@(bitrate),
                (__bridge NSString *)kVTCompressionPropertyKey_DataRateLimits:@[@((long long)(bitrate / 8 * 5 / 4)), @(1.0)],
                (__bridge NSString *)kVTCompressionPropertyKey_ExpectedFrameRate:@(fps),
                (__bridge NSString *)kVTCompressionPropertyKey_MaxKeyFrameInterval:@(fps*5)};
            if (VTSessionSetProperties(encoder,(__bridge CFDictionaryRef)props) || VTCompressionSessionPrepareToEncodeFrames(encoder)) return NULL;
            SCStreamConfiguration *cfg = [SCStreamConfiguration new];
            cfg.width=w; cfg.height=h; cfg.queueDepth=3; cfg.minimumFrameInterval=CMTimeMake(1,fps);
            cfg.pixelFormat=kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
            SCContentFilter *filter=[[SCContentFilter alloc] initWithDisplay:display excludingWindows:@[]];
            SCStream *stream=[[SCStream alloc] initWithFilter:filter configuration:cfg delegate:ctx];
            if (![stream addStreamOutput:ctx type:SCStreamOutputTypeScreen sampleHandlerQueue:dispatch_queue_create("StrokeSpan.Capture",NULL) error:nil]) return NULL;
            ctx.stream=stream;
            [stream startCaptureWithCompletionHandler:^(NSError *error){if(error)ctx.failed=YES;}];
            return (__bridge_retained void *)ctx;
        }
        return NULL;
    }
}

int ss_next(void *ptr,int force,const uint8_t **out) {
    @autoreleasepool {
        if (@available(macOS 12.3,*)) {
            SSVideo *ctx=(__bridge SSVideo *)ptr;
            if (ctx.failed) return -1;
            id sample = nil;
            if (dispatch_semaphore_wait(ctx.ready,dispatch_time(DISPATCH_TIME_NOW,50*NSEC_PER_MSEC))) {
                if (!force || !ctx.last) return 0;
                sample = ctx.last;
            } else {
                @synchronized(ctx){sample=ctx.pending;ctx.pending=nil;}
                ctx.last = sample;
            }
            if (!sample) return -1;
            CMSampleBufferRef buffer=(__bridge CMSampleBufferRef)sample;
            NSDictionary *opts=force?@{(__bridge NSString *)kVTEncodeFrameOptionKey_ForceKeyFrame:@YES}:nil;
            dispatch_semaphore_t done=dispatch_semaphore_create(0);
            __block NSData *result=nil;
            BOOL hevc=ctx.hevc;
            OSStatus err=VTCompressionSessionEncodeFrameWithOutputHandler(ctx.encoder,CMSampleBufferGetImageBuffer(buffer),
                CMClockGetTime(CMClockGetHostTimeClock()),kCMTimeInvalid,(__bridge CFDictionaryRef)opts,NULL,
                ^(OSStatus status,VTEncodeInfoFlags flags,CMSampleBufferRef encoded){
                    if (!status && encoded) result=annexB(encoded,hevc);
                    dispatch_semaphore_signal(done);
                });
            if (err || dispatch_semaphore_wait(done,dispatch_time(DISPATCH_TIME_NOW,NSEC_PER_SEC)) || !result) return -1;
            ctx.output=result;
            *out=result.bytes;
            return (int)result.length;
        }
        return -1;
    }
}
void ss_close(void *ptr) {
    @autoreleasepool {
        if (@available(macOS 12.3,*)) {
            SSVideo *ctx=(__bridge_transfer SSVideo *)ptr;
            [ctx.stream stopCaptureWithCompletionHandler:nil];
            ctx.stream=nil;
        }
    }
}
int ss_set_bitrate(void *ptr,unsigned bitrate) {
    @autoreleasepool {
        if (@available(macOS 12.3,*)) {
            SSVideo *ctx=(__bridge SSVideo *)ptr;
            NSDictionary *props=@{
                (__bridge NSString *)kVTCompressionPropertyKey_AverageBitRate:@(bitrate),
                (__bridge NSString *)kVTCompressionPropertyKey_DataRateLimits:@[@((long long)(bitrate / 8 * 5 / 4)), @(1.0)]};
            return VTSessionSetProperties(ctx.encoder,(__bridge CFDictionaryRef)props);
        }
        return -1;
    }
}
