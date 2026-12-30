// In-process, output-free OCR fallback for a verified disposable Auth client.
// Win32 PrintWindow PW_CLIENTONLY; installed Windows.Media.Ocr en-US only.
#define NOMINMAX
#include <windows.h>
#include <dwmapi.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Globalization.h>
#include <winrt/Windows.Graphics.Imaging.h>
#include <winrt/Windows.Media.Ocr.h>
#include <winrt/Windows.Storage.Streams.h>
#include <algorithm>
#include <array>
#include <cmath>
#include <cwctype>
#include <string>
#include <string_view>
#include <cstdint>
#include <thread>
#include <vector>

namespace {
using namespace winrt;
using namespace Windows::Graphics::Imaging;
using namespace Windows::Media::Ocr;
struct Match { unsigned count{}; double top{}, bottom{}, left{}, right{}; };
struct Captured {
    HDC dc{}; HBITMAP image{}; HGDIOBJ previous{}; void* bytes{};
    ~Captured() {
        if (previous && previous != HGDI_ERROR) SelectObject(dc, previous);
        if (image) DeleteObject(image);
        if (dc) DeleteDC(dc);
    }
};
// No global window enumeration or inspection. Only the exact caller-provided
// target and PID; fail on stale, minimized, obscured by foreground, or cloaked.
bool exact_client(HWND hwnd, DWORD pid, RECT& box) {
    DWORD owner{}; DWORD cloak{};
    return hwnd && pid && GetWindowThreadProcessId(hwnd, &owner) != 0 && owner == pid &&
        GetAncestor(hwnd, GA_ROOT)==hwnd && GetForegroundWindow()==hwnd &&
        IsWindowVisible(hwnd) && !IsIconic(hwnd) &&
        SUCCEEDED(DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &cloak, sizeof(cloak))) && !cloak &&
        GetClientRect(hwnd,&box) && box.right>box.left && box.bottom>box.top;
}
std::wstring normalize(std::wstring_view raw) {
    std::wstring out;
    bool space=false;
    for (wchar_t ch : raw) {
        if (iswspace(ch)) { space=!out.empty(); continue; }
        if (space) out+=L' ';
        space=false; out+=static_cast<wchar_t>(towlower(ch));
    }
    return out;
}
int recognize(HWND hwnd, DWORD pid) {
    RECT rect{}, after{};
    if (!exact_client(hwnd,pid,rect)) return 10;
    const int width=rect.right-rect.left, height=rect.bottom-rect.top;
    if (width<300 || height<250 || width>4096 || height>4096) return 11;
    if (!OcrEngine::IsLanguageSupported(Windows::Globalization::Language(L"en-US"))) return 12;
    auto engine=OcrEngine::TryCreateFromLanguage(Windows::Globalization::Language(L"en-US"));
    if (!engine || static_cast<unsigned>(std::max(width,height))>OcrEngine::MaxImageDimension()) return 12;
    // Memory bitmap only. Never call GetDC(NULL), CopyFromScreen, desktop capture,
    // file save or any network service. PW_CLIENTONLY asks the target to render
    // its actual client. Unsupported GPU painting is a real failed observation.
    BITMAPINFO info{};
    info.bmiHeader.biSize=sizeof(BITMAPINFOHEADER);
    info.bmiHeader.biWidth=width; info.bmiHeader.biHeight=-height;
    info.bmiHeader.biPlanes=1; info.bmiHeader.biBitCount=32; info.bmiHeader.biCompression=BI_RGB;
    Captured frame;
    frame.dc=CreateCompatibleDC(nullptr);
    if (!frame.dc) return 13;
    frame.image=CreateDIBSection(frame.dc,&info,DIB_RGB_COLORS,&frame.bytes,nullptr,0);
    if (!frame.image || !frame.bytes) return 13;
    frame.previous=SelectObject(frame.dc,frame.image);
    if (!frame.previous || frame.previous==HGDI_ERROR) return 13;
    auto size=static_cast<size_t>(width)*height*4;
    SecureZeroMemory(frame.bytes,size);
    if (!PrintWindow(hwnd,frame.dc,PW_CLIENTONLY)) return 13;
    if (!exact_client(hwnd,pid,after) || after.right-after.left!=width || after.bottom-after.top!=height) return 10;
    Windows::Storage::Streams::DataWriter writer;
    auto const* first=static_cast<uint8_t const*>(frame.bytes);
    writer.WriteBytes(array_view<uint8_t const>(first,first+size));
    SoftwareBitmap bitmap(BitmapPixelFormat::Bgra8,width,height,BitmapAlphaMode::Ignore);
    bitmap.CopyFromBuffer(writer.DetachBuffer());
    SecureZeroMemory(frame.bytes,size);
    auto result=engine.RecognizeAsync(bitmap).get();
    bitmap.Close();
    if (!exact_client(hwnd,pid,after) || after.right-after.left!=width || after.bottom-after.top!=height) return 10;
    // Only whole OCR lines, case-folded and whitespace-normalized. Do not regex
    // substring-match Sign In with Link. Bounds come from detected words.
    constexpr std::array<std::wstring_view,4> labels={L"welcome back", L"email", L"password", L"sign in"};
    std::array<Match,4> hits{};
    std::vector<Match> splitLinkSuffixes;
    for (auto line : result.Lines()) {
        auto text=normalize(line.Text());
        size_t slot=labels.size();
        for (size_t i=0;i<labels.size();++i) if(text==labels[i]) slot=i;
        bool suffix=text==L"with link";
        if (slot==labels.size() && !suffix) continue;
        Match box{}; box.left=width; box.top=height;
        for (auto word:line.Words()) {
            auto r=word.BoundingRect();
            if (!(std::isfinite(r.X)&&std::isfinite(r.Y)&&std::isfinite(r.Width)&&std::isfinite(r.Height)) ||
                r.X<0 || r.Y<0 || r.Width<=0 || r.Height<=0 || r.X+r.Width>width || r.Y+r.Height>height) return 14;
            ++box.count; box.left=std::min(box.left,static_cast<double>(r.X));
            box.top=std::min(box.top,static_cast<double>(r.Y));
            box.right=std::max(box.right,static_cast<double>(r.X+r.Width));
            box.bottom=std::max(box.bottom,static_cast<double>(r.Y+r.Height));
        }
        if(!box.count) return 14;
        if(suffix) { splitLinkSuffixes.push_back(box); continue; }
        if(hits[slot].count) return 15; // ambiguous duplicate: never choose one
        hits[slot]=box;
    }
    for(auto const& hit:hits) if(!hit.count) return 16;
    for(size_t i=1;i<hits.size();++i) if(hits[i-1].bottom>=hits[i].top) return 17;
    // Reject a separately recognized 'with Link' adjacent below or beside Sign In.
    // A clipped/mispainted button cannot thereby establish the fixed Sign In.
    auto const& sign=hits.back();
    for(auto const& suffix:splitLinkSuffixes) {
        double lineHeight=sign.bottom-sign.top;
        if(suffix.top<sign.bottom+2*lineHeight && suffix.bottom>sign.top-lineHeight &&
           suffix.left<sign.right+4*lineHeight && suffix.right>sign.left-4*lineHeight) return 18;
    }
    return 0;
}
}

// Native process host invokes through P/Invoke; COM is initialized on an owned
// short-lived worker thread to avoid changing the host's apartment. No process
// spawn, no window clicks and no side effects on the app's account state.
extern "C" __declspec(dllexport) int __stdcall VerifyAuthClient(HWND hwnd, DWORD pid) noexcept {
    int status=19;
    try {
        std::thread worker([&] {
            try {
                winrt::init_apartment(winrt::apartment_type::multi_threaded);
                try { status=recognize(hwnd,pid); } catch(...) { status=19; }
                winrt::uninit_apartment();
            } catch(...) { status=19; }
        });
        worker.join();
    } catch(...) { return 19; }
    return status;
}
