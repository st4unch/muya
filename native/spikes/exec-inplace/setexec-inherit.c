// Run: cc -O2 -o /tmp/setexec-inherit setexec-inherit.c && /tmp/setexec-inherit 0 && /tmp/setexec-inherit 6   (PRD §10 "Second spike", D20)
// posix_spawn(SETEXEC | CLOEXEC_DEFAULT) with an explicit inherit list, N extra threads: first with the PTY
// master still FD_CLOEXEC (expected to be rejected), then with the flag cleared; stage 2 checks the result.
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>
#include <util.h>
extern char **environ;

static void *spin(void *a) { (void)a; for (;;) pause(); return 0; }

static int stage2(char **argv) {
  int m = atoi(argv[2]), leak = atoi(argv[3]);
  pid_t oldpid = atoi(argv[4]), c = atoi(argv[5]);
  write(m, "exit 7\n", 7);
  int st = 0;
  pid_t r = waitpid(c, &st, 0);
  printf("same_pid=%s master_inherited=%s unlisted_fd=%s child_reaped=%s status=%d\n",
         getpid() == oldpid ? "yes" : "NO", fcntl(m, F_GETFD) >= 0 ? "yes" : "NO",
         fcntl(leak, F_GETFD) >= 0 ? "LEAKED" : "closed", r == c ? "yes" : "NO", WEXITSTATUS(st));
  return 0;
}

static int setexec(char *self, char **nv, int m) {
  posix_spawnattr_t a;
  posix_spawnattr_init(&a);
  posix_spawnattr_setflags(&a, POSIX_SPAWN_SETEXEC | POSIX_SPAWN_CLOEXEC_DEFAULT);
  posix_spawn_file_actions_t f;
  posix_spawn_file_actions_init(&f);
  for (int fd = 0; fd < 3; fd++) posix_spawn_file_actions_addinherit_np(&f, fd);
  posix_spawn_file_actions_addinherit_np(&f, m);
  return posix_spawn(0, self, &f, &a, nv, environ); // returns only on failure
}

int main(int argc, char **argv) {
  if (argc > 1 && !strcmp(argv[1], "s2")) return stage2(argv);
  int threads = argc > 1 ? atoi(argv[1]) : 0;
  int m, s;
  if (openpty(&m, &s, 0, 0, 0)) { perror("openpty"); return 1; }
  fcntl(m, F_SETFD, FD_CLOEXEC);
  posix_spawn_file_actions_t fa;
  posix_spawn_file_actions_init(&fa);
  for (int fd = 0; fd < 3; fd++) posix_spawn_file_actions_adddup2(&fa, s, fd);
  posix_spawnattr_t at;
  posix_spawnattr_init(&at);
  posix_spawnattr_setflags(&at, POSIX_SPAWN_SETSID | POSIX_SPAWN_CLOEXEC_DEFAULT);
  pid_t c;
  char *sh[] = {"/bin/sh", 0};
  if (posix_spawn(&c, "/bin/sh", &fa, &at, sh, environ)) { perror("spawn"); return 1; }
  close(s);
  int leak = open("/dev/null", O_RDONLY); // not on the inherit list: must be closed in stage 2
  pthread_t t;
  for (int i = 0; i < threads; i++) pthread_create(&t, 0, spin, 0);
  usleep(100000);
  char a[16], b[16], d[16], e[16];
  snprintf(a, 16, "%d", m); snprintf(b, 16, "%d", leak); snprintf(d, 16, "%d", getpid()); snprintf(e, 16, "%d", c);
  char *nv[] = {argv[0], "s2", a, b, d, e, 0};
  printf("threads=%d\n", threads);
  fflush(stdout);
  int rc = setexec(argv[0], nv, m);
  printf("with FD_CLOEXEC on the master: rc=%d (%s)\n", rc, strerror(rc));
  fflush(stdout);
  fcntl(m, F_SETFD, 0);
  rc = setexec(argv[0], nv, m);
  printf("with the flag cleared: rc=%d (%s) -- exec FAILED\n", rc, strerror(rc));
  return 2;
}
