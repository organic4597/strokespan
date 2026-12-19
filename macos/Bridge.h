#include <stdbool.h>
#include <stdint.h>

// Negative code resumes a stored USB pairing. 0...999999 are formatted as six digits.
typedef struct {
    uint64_t device;
    uint32_t display;
    int32_t code;
    uint32_t fps;
    uint16_t edge;
    uint8_t quality;
    bool input;
    bool hardware;
    bool account;
} SSOptions;

// Probe can block for up to three seconds. All returned strings belong to Rust.
char *ss_usb_probe(void);
// Port 0 selects USB. LAN uses a specific private IPv4 address in host byte order.
bool ss_host_start(SSOptions options, uint32_t address, uint16_t port);
char *ss_lan_link(void);
char *ss_host_status(void);
void ss_host_stop(void);
void ss_free_string(char *string);

// Swift installs the transparent writing overlay callbacks before starting a host.
void ss_configure_overlay(
    void (*begin)(uint32_t),
    void (*stroke)(double, double, int32_t, double, uint32_t, double, double),
    void (*clear)(void),
    void (*hide)(void),
    void (*end)(void));

// Login and sign-out perform HTTPS requests. Invoke off the main thread.
int32_t ss_login(const char *account, const char *password);
bool ss_account_ready(void);
bool ss_sign_out(void);
