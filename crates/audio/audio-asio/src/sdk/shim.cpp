// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
// A flat C interface over the user's ASIO SDK, so that the SDK's constants, structures and C++
// calling conventions stay in the C++ compiler's hands and none are repeated in Rust. The Rust
// side is src/sdk/ffi.rs; keep the two in step.
//
// Every function that takes a driver must run on the thread that loaded it, except
// syrp_asio_signal_output_ready, which ASIO lets the host call from a buffer switch.

#include <windows.h>
#include <objbase.h>

#include "asiosys.h"
#include "asio.h"
#include "iasiodrv.h"

namespace {

// Message numbers shared with ffi.rs.
enum SyrpMessage : int {
    kUnknown = 0,
    kIsSupported,
    kEngineVersion,
    kResetRequest,
    kBufferSizeChange,
    kResyncRequest,
    kLatenciesChanged,
    kOverload,
    kSupportsTimeInfo,
    kSupportsTimeCode,
};

struct SyrpHost {
    void (*buffer_switch)(int half);
    void (*sample_rate_changed)(double rate);
    int (*message)(int message, int subject);
};

// Drivers keep the address of the callback table, so both are static. They are written before
// any driver call that can use them and always with the same values.
SyrpHost g_host = {};
ASIOCallbacks g_callbacks = {};

int message_number(long selector) {
    switch (selector) {
        case kAsioSelectorSupported: return kIsSupported;
        case kAsioEngineVersion: return kEngineVersion;
        case kAsioResetRequest: return kResetRequest;
        case kAsioBufferSizeChange: return kBufferSizeChange;
        case kAsioResyncRequest: return kResyncRequest;
        case kAsioLatenciesChanged: return kLatenciesChanged;
        case kAsioOverload: return kOverload;
        case kAsioSupportsTimeInfo: return kSupportsTimeInfo;
        case kAsioSupportsTimeCode: return kSupportsTimeCode;
        default: return kUnknown;
    }
}

void on_buffer_switch(long half, ASIOBool) {
    g_host.buffer_switch(static_cast<int>(half));
}

ASIOTime* on_buffer_switch_time_info(ASIOTime*, long half, ASIOBool) {
    g_host.buffer_switch(static_cast<int>(half));
    return nullptr;
}

void on_sample_rate_changed(ASIOSampleRate rate) {
    g_host.sample_rate_changed(static_cast<double>(rate));
}

long on_message(long selector, long value, void*, double*) {
    const int message = message_number(selector);
    const int subject = message == kIsSupported ? message_number(value) : kUnknown;
    return g_host.message(message, subject);
}

// Splits a sample type into its parts; false if there is no such integer or float type.
bool describe(ASIOSampleType type, int* bytes, int* bits, int* is_float, int* big_endian) {
    const auto set = [&](int by, int bi, int fl, int be) {
        *bytes = by;
        *bits = bi;
        *is_float = fl;
        *big_endian = be;
        return true;
    };
    switch (type) {
        case ASIOSTInt16LSB: return set(2, 16, 0, 0);
        case ASIOSTInt24LSB: return set(3, 24, 0, 0);
        case ASIOSTInt32LSB: return set(4, 32, 0, 0);
        case ASIOSTFloat32LSB: return set(4, 32, 1, 0);
        case ASIOSTFloat64LSB: return set(8, 64, 1, 0);
        case ASIOSTInt32LSB16: return set(4, 16, 0, 0);
        case ASIOSTInt32LSB18: return set(4, 18, 0, 0);
        case ASIOSTInt32LSB20: return set(4, 20, 0, 0);
        case ASIOSTInt32LSB24: return set(4, 24, 0, 0);
        case ASIOSTInt16MSB: return set(2, 16, 0, 1);
        case ASIOSTInt24MSB: return set(3, 24, 0, 1);
        case ASIOSTInt32MSB: return set(4, 32, 0, 1);
        case ASIOSTFloat32MSB: return set(4, 32, 1, 1);
        case ASIOSTFloat64MSB: return set(8, 64, 1, 1);
        case ASIOSTInt32MSB16: return set(4, 16, 0, 1);
        case ASIOSTInt32MSB18: return set(4, 18, 0, 1);
        case ASIOSTInt32MSB20: return set(4, 20, 0, 1);
        case ASIOSTInt32MSB24: return set(4, 24, 0, 1);
        default: return false;
    }
}

}  // namespace

extern "C" {

// ---- The driver thread: a COM apartment that dispatches window messages. ----

HANDLE syrp_asio_event_new() { return CreateEventW(nullptr, FALSE, FALSE, nullptr); }
void syrp_asio_event_set(HANDLE event) { SetEvent(event); }
void syrp_asio_event_free(HANDLE event) { CloseHandle(event); }

int syrp_asio_thread_enter() {
    return CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
}

void syrp_asio_thread_leave() { CoUninitialize(); }

// Dispatches this thread's window messages until `event` is set.
void syrp_asio_wait(HANDLE event) {
    for (;;) {
        const DWORD woken = MsgWaitForMultipleObjectsEx(1, &event, INFINITE, QS_ALLINPUT,
                                                        MWMO_INPUTAVAILABLE);
        if (woken != WAIT_OBJECT_0 + 1) return;
        MSG message;
        while (PeekMessageW(&message, nullptr, 0, 0, PM_REMOVE)) {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

// ---- Loading. ----

// `clsid` is a null-terminated string in registry form. Returns an HRESULT.
int syrp_asio_load(const wchar_t* clsid, IASIO** driver) {
    CLSID id;
    const HRESULT parsed = CLSIDFromString(clsid, &id);
    if (FAILED(parsed)) return parsed;
    // ASIO drivers have no interface id of their own: the class id serves as both.
    return CoCreateInstance(id, nullptr, CLSCTX_INPROC_SERVER, id,
                            reinterpret_cast<void**>(driver));
}

void syrp_asio_unload(IASIO* driver) { driver->Release(); }

// Returns 1 if the driver initialised.
int syrp_asio_init(IASIO* driver) {
    return driver->init(GetDesktopWindow()) == ASIOTrue ? 1 : 0;
}

// ---- Calls. Each returns the driver's own code; syrp_asio_status says what it means. ----

// 0: success. 1: no hardware, or the call is not there. 2: any other error.
int syrp_asio_status(int code) {
    if (code == ASE_OK || code == static_cast<int>(ASE_SUCCESS)) return 0;
    return code == ASE_NotPresent ? 1 : 2;
}

int syrp_asio_channel_counts(IASIO* driver, int* inputs, int* outputs) {
    long in = 0, out = 0;
    const ASIOError result = driver->getChannels(&in, &out);
    *inputs = in;
    *outputs = out;
    return result;
}

// `bytes` is 0 for a type that is neither integer nor float. `name` has room for 64 units.
int syrp_asio_channel(IASIO* driver, int is_input, int index, wchar_t* name, int* bytes,
                      int* bits, int* is_float, int* big_endian) {
    ASIOChannelInfo info = {};
    info.channel = index;
    info.isInput = is_input ? ASIOTrue : ASIOFalse;
    const ASIOError result = driver->getChannelInfo(&info);
    info.name[sizeof(info.name) - 1] = '\0';
    if (MultiByteToWideChar(CP_ACP, 0, info.name, -1, name, 64) == 0) name[0] = L'\0';
    if (!describe(info.type, bytes, bits, is_float, big_endian)) *bytes = 0;
    return result;
}

int syrp_asio_buffer_limits(IASIO* driver, int* min, int* max, int* preferred, int* granularity) {
    long lo = 0, hi = 0, best = 0, step = 0;
    const ASIOError result = driver->getBufferSize(&lo, &hi, &best, &step);
    *min = lo;
    *max = hi;
    *preferred = best;
    *granularity = step;
    return result;
}

int syrp_asio_latencies(IASIO* driver, int* input, int* output) {
    long in = 0, out = 0;
    const ASIOError result = driver->getLatencies(&in, &out);
    *input = in;
    *output = out;
    return result;
}

int syrp_asio_supports_rate(IASIO* driver, double rate) { return driver->canSampleRate(rate); }

int syrp_asio_sample_rate(IASIO* driver, double* rate) {
    ASIOSampleRate now = 0;
    const ASIOError result = driver->getSampleRate(&now);
    *rate = static_cast<double>(now);
    return result;
}

int syrp_asio_set_sample_rate(IASIO* driver, double rate) { return driver->setSampleRate(rate); }

// Creates `count` double buffers. `is_input` and `channels` have `count` entries and `halves`
// has twice that many.
int syrp_asio_create_buffers(IASIO* driver, const int* is_input, const int* channels, int count,
                             int frames, const SyrpHost* host, void** halves) {
    auto* infos = new ASIOBufferInfo[count]();
    for (int i = 0; i < count; ++i) {
        infos[i].isInput = is_input[i] ? ASIOTrue : ASIOFalse;
        infos[i].channelNum = channels[i];
    }
    g_host = *host;
    g_callbacks.bufferSwitch = &on_buffer_switch;
    g_callbacks.sampleRateDidChange = &on_sample_rate_changed;
    g_callbacks.asioMessage = &on_message;
    g_callbacks.bufferSwitchTimeInfo = &on_buffer_switch_time_info;
    const ASIOError result = driver->createBuffers(infos, count, frames, &g_callbacks);
    for (int i = 0; i < count; ++i) {
        halves[2 * i] = infos[i].buffers[0];
        halves[2 * i + 1] = infos[i].buffers[1];
    }
    delete[] infos;
    return result;
}

int syrp_asio_dispose_buffers(IASIO* driver) { return driver->disposeBuffers(); }
int syrp_asio_start(IASIO* driver) { return driver->start(); }
int syrp_asio_stop(IASIO* driver) { return driver->stop(); }
int syrp_asio_control_panel(IASIO* driver) { return driver->controlPanel(); }
int syrp_asio_signal_output_ready(IASIO* driver) { return driver->outputReady(); }

}  // extern "C"
