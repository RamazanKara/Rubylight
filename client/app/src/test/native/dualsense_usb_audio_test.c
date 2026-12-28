// Exercise the real writer with a deterministic USB backend, without opening devices.
#define USB_AUDIO_TEST
#define clock_gettime fake_clock_gettime
#define ioctl fake_ioctl
#define fcntl fake_fcntl
#define close fake_close
#define poll fake_poll
#include "../../main/jni/moonlight-core/dualsense_usb_audio.c"
#include <assert.h>
#include <stdarg.h>

static struct usbdevfs_urb* pending[2];
static int pending_count, closes, speed = 3, speed_error;
// Simulated time: each completed transfer takes completion_us, or its own entry in completion_list.
static int64_t now_us;
static int completion_us = 4000, completions;
static const int* completion_list;
static int disconnect_after = -1;
static short poll_events;
static bool expect_silence;
static bool fail_submit, bad_packet, disconnected, timeout;

int fake_clock_gettime(clockid_t clock, struct timespec* time) {
    assert(clock == CLOCK_MONOTONIC);
    time->tv_sec = now_us / 1000000;
    time->tv_nsec = now_us % 1000000 * 1000;
    return 0;
}

int fake_fcntl(int fd, int command, ...) {
    assert(fd == 10 && command == F_DUPFD_CLOEXEC);
    return 11;
}

int fake_close(int fd) {
    assert(fd == 11);
    // Kernel cancellation completes before the production writer frees these buffers.
    for (int i = 0; i < pending_count; i++) {
        assert(pending[i]->buffer != NULL);
        memset(pending[i]->buffer, 0, USB_AUDIO_BYTES);
    }
    pending_count = 0;
    closes++;
    return 0;
}

int fake_poll(struct pollfd* fds, nfds_t count, int milliseconds) {
    assert(count == 1 && fds[0].fd == 11 && milliseconds > 0 && milliseconds <= 50);
    assert(timeout);
    fds[0].revents = poll_events;
    return poll_events ? 1 : 0;
}

#ifdef __ANDROID__
int fake_ioctl(int fd, int request, ...) {
#else
int fake_ioctl(int fd, unsigned long request, ...) {
#endif
    uint32_t code = (uint32_t)request;
    if (code == (uint32_t)USBDEVFS_GET_SPEED) {
        if (speed < 0) errno = speed_error;
        return speed;
    }
    assert(fd == 11);
    va_list args;
    va_start(args, request);
    void* argument = va_arg(args, void*);
    va_end(args);
    if (code == (uint32_t)USBDEVFS_SUBMITURB) {
        if (fail_submit) { errno = EIO; return -1; }
        struct usbdevfs_urb* urb = argument;
        assert(pending_count < 2);
        assert(urb->type == USBDEVFS_URB_TYPE_ISO && (urb->endpoint == 1 || urb->endpoint == 0x82));
        assert(urb->flags == USBDEVFS_URB_ISO_ASAP);
        int packet = urb->endpoint == 1 ? 384 : 196;
        assert(urb->number_of_packets == 4 && urb->buffer_length == packet * 4);
        for (int i = 0; i < 4; i++) assert(urb->iso_frame_desc[i].length == (unsigned)packet);
        if (expect_silence) {
            for (int i = 0; i < urb->buffer_length; i++) assert(((uint8_t*)urb->buffer)[i] == 0);
        }
        pending[pending_count++] = urb;
        return 0;
    }
    assert(code == (uint32_t)USBDEVFS_REAPURBNDELAY);
    if (disconnected || timeout || (disconnect_after >= 0 && completions >= disconnect_after)) {
        errno = timeout ? EAGAIN : ENODEV;
        return -1;
    }
    assert(pending_count > 0);
    now_us += completion_list ? completion_list[completions] : completion_us;
    completions++;
    struct usbdevfs_urb* urb = pending[0];
    pending[0] = pending[--pending_count];
    urb->iso_frame_desc[0].status = bad_packet ? -EXDEV : 0;
    if (urb->endpoint == 0x82) {
        for (int i = 0; i < 4; i++) {
            urb->iso_frame_desc[i].actual_length = 192;
            memset((uint8_t*)urb->buffer + i * 196, i + 1, 192);
        }
    }
    *(struct usbdevfs_urb**)argument = urb;
    return 0;
}

// Opens the playback endpoint as on Linux before 4.13, which cannot report the speed, and writes silence.
static bool plays_without_speed(int interval, int transfer_us, const int* transfer_list) {
    static const uint8_t silence[USB_AUDIO_BYTES];
    completion_us = transfer_us;
    completion_list = transfer_list;
    completions = 0;
    expect_silence = true;
    USB_AUDIO* audio = usb_audio_open(10, 1, interval);
    assert(audio);
    bool plays = usb_audio_write(audio, silence);
    expect_silence = false;
    if (plays) {
        // The timing is checked once, not before every block of sound.
        uint8_t samples[USB_AUDIO_BYTES];
        memset(samples, 0x42, sizeof(samples));
        completion_list = NULL;
        completions = 0;
        assert(usb_audio_write(audio, samples) && completions == 1);
    }
    completion_list = NULL;
    completion_us = 4000;
    int closed = closes;
    usb_audio_close(audio);
    assert(closes == closed + 1 && pending_count == 0);
    return plays;
}

static void test_unknown_speed(void) {
    speed = -1;
    // Only a kernel without the query leads to a timed check. Other errors stay errors.
    int errors[] = {EACCES, ENODEV, EPERM, EINVAL};
    for (int i = 0; i < 4; i++) {
        speed_error = errors[i];
        assert(!usb_audio_open(10, 1, 1) && !usb_audio_open(10, 1, 4));
    }
    speed_error = ENOTTY;
    assert(!usb_audio_open(10, 1, 2) && !usb_audio_open(10, 1, 0));
    assert(!usb_mic_open(10, 0x82, 1) && !usb_mic_open(10, 0x82, 4));

    // Four 1 ms packets: full speed with interval 1, high speed with interval 4.
    assert(plays_without_speed(1, 4000, NULL));
    assert(plays_without_speed(4, 4000, NULL));
    // Interval 1 at high speed is 125 us, interval 4 at full speed is 8 ms.
    assert(!plays_without_speed(1, 500, NULL));
    assert(!plays_without_speed(4, 32000, NULL));
    // A busy device may read a few completions late. Start-up time does not count.
    static const int busy[] = {30000, 4000, 11000, 200, 4000, 4300, 3700, 4000, 4000, 4000};
    assert(plays_without_speed(1, 0, busy));
    // One spoiled check is repeated.
    static const int spoiled[] = {4000, 9000, 100, 9000, 100, 4000, 4000, 4000, 4000, 4000, 4000, 4000, 4000, 4000};
    assert(plays_without_speed(1, 0, spoiled));
    // Neither stalls nor two transfers that complete together make the wrong interval look right.
    int stalled[32], paired[32];
    for (int i = 0; i < 32; i++) {
        stalled[i] = i % 5 == 2 ? 28000 : 500;
        paired[i] = i % 2 ? 4000 : 0;
    }
    assert(!plays_without_speed(1, 0, stalled));
    assert(!plays_without_speed(1, 0, paired));
    disconnect_after = 5; // Unplugged during the check.
    assert(!plays_without_speed(1, 4000, NULL) && errno == ENODEV);
    disconnect_after = -1;
    timeout = true;
    assert(!plays_without_speed(1, 4000, NULL) && errno == ETIMEDOUT);
    poll_events = POLLHUP; // Unplugged while waiting.
    assert(!plays_without_speed(1, 4000, NULL) && errno == ENODEV);
    poll_events = 0;
    timeout = false;

    bool* failures[] = {&fail_submit, &bad_packet, &disconnected, &timeout};
    for (int i = 0; i < 4; i++) {
        *failures[i] = true;
        assert(!plays_without_speed(1, 4000, NULL));
        assert(!bad_packet || errno == EXDEV);
        *failures[i] = false;
    }
    speed = 3;
}

int main(void) {
    uint8_t samples[USB_AUDIO_BYTES];
    memset(samples, 0x42, sizeof(samples));
    assert(!usb_audio_open(10, 0, 4));
    assert(!usb_audio_open(10, 1, 1));
    speed = 2;
    assert(!usb_audio_open(10, 1, 4));
    USB_AUDIO* audio = usb_audio_open(10, 1, 1);
    assert(audio);
    assert(usb_audio_write(audio, samples));
    assert(pending_count == 2);
    assert(memcmp(audio->samples[0], samples, sizeof(samples)) == 0);
    assert(usb_audio_write(audio, samples));
    assert(pending_count == 2);
    usb_audio_close(audio);
    assert(closes == 1 && pending_count == 0);
    speed = 3;
    bool* failures[] = {&fail_submit, &bad_packet, &disconnected, &timeout};
    for (int i = 0; i < 4; i++) {
        audio = usb_audio_open(10, 1, 4);
        assert(audio);
        *failures[i] = true;
        assert(!usb_audio_write(audio, samples));
        usb_audio_close(audio);
        assert(pending_count == 0);
        *failures[i] = false;
    }
    assert(closes == 5);
    assert(!usb_mic_open(10, 2, 4));
    audio = usb_mic_open(10, 0x82, 4);
    assert(audio);
    assert(usb_mic_read(audio, samples) == 768);
    for (int i = 0; i < 768; i++) assert(samples[i] == i / 192 + 1);
    bad_packet = true;
    assert(usb_mic_read(audio, samples) == -1);
    usb_audio_close(audio);
    assert(closes == 6 && pending_count == 0);
    bad_packet = false;
    test_unknown_speed();
    return 0;
}
