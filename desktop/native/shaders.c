// Build the pinned GPUI HLSL with the system D3D compiler when fxc isn't installed.
#define COBJMACROS
#include <windows.h>
#include <d3dcompiler.h>
#include <stdio.h>

int wmain(int argc, wchar_t **argv) {
    if (argc != 2) return 1;
    const char *modules[] = {"quad", "opaque_quad", "shadow", "path_tile",
        "underline", "monochrome_sprite", "subpixel_sprite", "polychrome_sprite"};
    for (size_t i = 0; i < ARRAYSIZE(modules); ++i) {
        for (int pixel = 0; pixel < 2; ++pixel) {
            char entry[64], name[64];
            snprintf(entry, sizeof(entry), "%s_%s", modules[i], pixel ? "fragment" : "vertex");
            snprintf(name, sizeof(name), "%s_%s.cso", modules[i], pixel ? "ps" : "vs");
            ID3DBlob *out = NULL, *errors = NULL;
            HRESULT result = D3DCompileFromFile(argv[1], NULL, NULL, entry,
                pixel ? "ps_4_1" : "vs_4_1", D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &out, &errors);
            if (errors) {
                fwrite(ID3D10Blob_GetBufferPointer(errors), 1, ID3D10Blob_GetBufferSize(errors), stderr);
                ID3D10Blob_Release(errors);
            }
            if (FAILED(result)) return 2;
            FILE *file = fopen(name, "wb");
            size_t bytes = ID3D10Blob_GetBufferSize(out);
            if (!file || fwrite(ID3D10Blob_GetBufferPointer(out), 1, bytes, file) != bytes || fclose(file)) return 3;
            ID3D10Blob_Release(out);
        }
    }
    return 0;
}
