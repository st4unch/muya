// verify-resize.sh: a fresh terminal of the plain library, fed the recorded bytes at the recorded sizes. Prints its visible rows.
//   vt-replay <file>    the file holds "S <cols> <rows>\n" and "O <length>\n<bytes>", in order
#include <ghostty/vt.h>
#include <stdio.h>
#include <stdlib.h>

int main(int argc, char **argv) {
  FILE *f = argc > 1 ? fopen(argv[1], "rb") : NULL;
  GhosttyTerminal t = NULL;
  int kind, rows = 0;
  if (!f) return 2;
  while ((kind = fgetc(f)) != EOF) {
    int a, b;
    if (kind == 'S') {
      if (fscanf(f, " %d %d", &a, &b) != 2 || fgetc(f) != '\n') return 2;
      rows = b;
      if (t) ghostty_terminal_resize(t, a, b, 8, 16);
      else if (ghostty_terminal_new(NULL, &t, (GhosttyTerminalOptions){.cols = a, .rows = b, .max_scrollback = 5500000}) != GHOSTTY_SUCCESS) return 2;
    } else {
      if (fscanf(f, " %d", &a) != 1 || fgetc(f) != '\n' || a < 0) return 2;
      uint8_t *p = malloc(a + 1);
      if (!p || fread(p, 1, a, f) != (size_t)a) return 2;
      if (t) ghostty_terminal_vt_write(t, p, a);
      free(p);
    }
  }
  if (!t) return 2;
  GhosttyFormatterTerminalOptions o = {0};
  o.size = sizeof o; o.emit = GHOSTTY_FORMATTER_FORMAT_PLAIN; o.trim = false;
  o.extra.size = sizeof o.extra; o.extra.screen.size = sizeof o.extra.screen;
  GhosttyFormatter m;
  uint8_t *out; size_t n;
  if (ghostty_formatter_terminal_new(NULL, &m, t, o) != GHOSTTY_SUCCESS || ghostty_formatter_format_alloc(m, NULL, &out, &n) != GHOSTTY_SUCCESS) return 2;
  size_t at = n;
  for (int lines = 0; at > 0; at--) if (out[at - 1] == '\n' && ++lines == rows) break;
  fwrite(out + at, 1, n - at, stdout);
  return 0;
}
