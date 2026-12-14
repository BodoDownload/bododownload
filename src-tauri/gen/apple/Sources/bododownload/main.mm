#include "bindings/bindings.h"
#include <stdint.h>

extern "C" {
    void bodo_export_file(const char *, void (*)(int32_t));
    bool bodo_exclude_from_backup(const char *);
    void bodo_register_files(decltype(&bodo_export_file), decltype(&bodo_exclude_from_backup));
}

int main(int argc, char * argv[]) {
    bodo_register_files(bodo_export_file, bodo_exclude_from_backup);
    ffi::start_app();
    return 0;
}
