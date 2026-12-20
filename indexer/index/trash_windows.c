#define COBJMACROS
#define INITGUID
#include <windows.h>
#include <shlobj.h>
#include <shlguid.h>
#include <stdbool.h>

bool jffi_trash_windows(const WCHAR *path, WCHAR *result_path, size_t capacity) {
    HRESULT result = CoInitializeEx(NULL, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    if (FAILED(result)) return false;

    IShellItem *item = NULL;
    IShellItem *parent = NULL;
    IShellItem *bin = NULL;
    IShellItem *recycled = NULL;
    ITransferSource *transfer = NULL;
    bool success = false;

    result = SHCreateItemFromParsingName(path, NULL, &IID_IShellItem, (void **)&item);
    if (FAILED(result)) goto cleanup;
    result = IShellItem_GetParent(item, &parent);
    if (FAILED(result)) goto cleanup;
    result = IShellItem_BindToHandler(parent, NULL, &BHID_Transfer, &IID_ITransferSource, (void **)&transfer);
    if (FAILED(result)) goto cleanup;
    result = SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, NULL, &IID_IShellItem, (void **)&bin);
    if (FAILED(result)) goto cleanup;

    // RecycleItem is distinct from RemoveItem and has no permanent-delete fallback.
    result = ITransferSource_RecycleItem(transfer, item, bin, TSF_NORMAL, &recycled);
    success = result == S_OK;
    if (success && recycled && result_path) {
        PWSTR actual = NULL;
        if (SUCCEEDED(IShellItem_GetDisplayName(recycled, SIGDN_FILESYSPATH, &actual))) {
            if (wcslen(actual) < capacity) wcscpy(result_path, actual);
            CoTaskMemFree(actual);
        }
    }

cleanup:
    if (recycled != NULL) IShellItem_Release(recycled);
    if (bin != NULL) IShellItem_Release(bin);
    if (transfer != NULL) ITransferSource_Release(transfer);
    if (parent != NULL) IShellItem_Release(parent);
    if (item != NULL) IShellItem_Release(item);
    CoUninitialize();
    return success;
}

// Move the actual Shell item out of the bin so the Shell also handles the
// recycle metadata. TSF_FAIL_EXIST forbids replacement and automatic renaming.
bool jffi_restore_windows(const WCHAR *path, const WCHAR *directory, const WCHAR *name) {
    HRESULT hr = CoInitializeEx(NULL, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    if (FAILED(hr)) return false;
    bool restored = false;
    IShellItem *bin = NULL, *destination = NULL, *item = NULL, *moved = NULL;
    IEnumShellItems *items = NULL;
    ITransferSource *transfer = NULL;
    hr = SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, NULL, &IID_IShellItem, (void **)&bin);
    if (FAILED(hr)) goto cleanup;
    hr = SHCreateItemFromParsingName(directory, NULL, &IID_IShellItem, (void **)&destination);
    if (FAILED(hr)) goto cleanup;
    hr = IShellItem_BindToHandler(bin, NULL, &BHID_Transfer, &IID_ITransferSource, (void **)&transfer);
    if (FAILED(hr)) goto cleanup;
    hr = IShellItem_BindToHandler(bin, NULL, &BHID_EnumItems, &IID_IEnumShellItems, (void **)&items);
    if (FAILED(hr)) goto cleanup;
    while (IEnumShellItems_Next(items, 1, &item, NULL) == S_OK) {
        PWSTR actual = NULL;
        bool found = false;
        if (SUCCEEDED(IShellItem_GetDisplayName(item, SIGDN_FILESYSPATH, &actual))) {
            found = wcscmp(actual, path) == 0;
            CoTaskMemFree(actual);
        }
        if (found) {
            restored = ITransferSource_MoveItem(transfer, item, destination, name, TSF_FAIL_EXIST, &moved) == S_OK;
            IShellItem_Release(item);
            break;
        }
        IShellItem_Release(item);
    }
cleanup:
    if (moved) IShellItem_Release(moved);
    if (items) IEnumShellItems_Release(items);
    if (transfer) ITransferSource_Release(transfer);
    if (destination) IShellItem_Release(destination);
    if (bin) IShellItem_Release(bin);
    CoUninitialize();
    return restored;
}
