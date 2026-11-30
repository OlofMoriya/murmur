// Mach-O symbol lookup adapted from yabai (MIT), src/misc/macho_dlsym.h.
// Copyright (c) 2019 Åsmund Vikane
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

#include <mach-o/dyld.h>
#include <mach-o/nlist.h>
#include <stdint.h>
#include <string.h>

// Resolve a non-exported function in an already-loaded image in this process.
static void *pg_image_symbol(const char *path, const char *name) {
    const size_t length = strlen(name) + 1;
    for (uint32_t i = 0; i < _dyld_image_count(); i++) {
        const char *image = _dyld_get_image_name(i);
        if (!image || strcmp(image, path)) continue;
        const struct mach_header_64 *header = (const void *)_dyld_get_image_header(i);
        if (!header || header->magic != MH_MAGIC_64) return NULL;
        const uintptr_t slide = _dyld_get_image_vmaddr_slide(i);
        const struct symtab_command *table = NULL;
        const struct segment_command_64 *linkedit = NULL;
        const uint8_t *p = (const void *)(header + 1);
        for (uint32_t j = 0; j < header->ncmds; j++) {
            const struct load_command *command = (const void *)p;
            if (command->cmd == LC_SYMTAB) table = (const void *)command;
            if (command->cmd == LC_SEGMENT_64) {
                const struct segment_command_64 *segment = (const void *)command;
                if (!strcmp(segment->segname, SEG_LINKEDIT)) linkedit = segment;
            }
            p += command->cmdsize;
        }
        if (!table || !linkedit) return NULL;
        const uintptr_t base = linkedit->vmaddr - linkedit->fileoff + slide;
        const struct nlist_64 *symbols = (const void *)(base + table->symoff);
        const char *strings = (const void *)(base + table->stroff);
        for (uint32_t j = 0; j < table->nsyms; j++) {
            const struct nlist_64 *symbol = &symbols[j];
            const uint32_t offset = symbol->n_un.n_strx;
            if ((symbol->n_type & N_TYPE) == N_SECT && offset < table->strsize &&
                length <= table->strsize - offset && !memcmp(strings + offset, name, length)) {
                return (void *)(symbol->n_value + slide);
            }
        }
        return NULL;
    }
    return NULL;
}
