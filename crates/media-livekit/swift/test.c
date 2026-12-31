// What Speech.swift promises the app, with its made-up recognizer (scripts/speech-macos.sh --test):
// the last call is the last, however and whenever one is thrown away, as the app frees what it gave
// on it; and no more than two seconds of sound wait.

#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

typedef void (*understood)(void *, const char *, int32_t, int32_t);
void *yapp_speech_begin(const char *, double, void *, understood);
void yapp_speech_hear(void *, const float *, intptr_t);
void yapp_speech_finish(void *);
void yapp_speech_drop(void *);

enum { ROUNDS = 1500, RATE = 48000, PIECE = RATE / 50 };

// What the app gave, but never freed here, so that a call after the last can be seen.
struct given {
  atomic_int over, late, words, last;
};

static void said(void *context, const char *text, int32_t done, int32_t end) {
  struct given *one = context;
  (void)done;
  (void)end;
  if (text == NULL) {
    atomic_fetch_add(&one->over, 1);
    return;
  }
  atomic_fetch_add(&one->late, atomic_load(&one->over));
  atomic_fetch_add(&one->words, 1);
  atomic_store(&one->last, atoi(text));
  // Long enough for the last call to come while this one still uses it, if it can.
  usleep(100);
  atomic_fetch_add(&one->late, atomic_load(&one->over));
}

static void waits_for_the_last(struct given *one) {
  for (int i = 0; i < 5000 && atomic_load(&one->over) == 0; i++) usleep(1000);
}

int main(void) {
  static struct given all[ROUNDS];
  static float sound[PIECE];
  int words = 0, wrong = 0;
  for (int i = 0; i < ROUNDS; i++) {
    void *one = yapp_speech_begin("made-up-words", RATE, &all[i], said);
    yapp_speech_hear(one, sound, PIECE);
    usleep(i % 40 * 50);
    if (i % 3 == 0) yapp_speech_finish(one);
    yapp_speech_drop(one);
  }
  for (int i = 0; i < ROUNDS; i++) waits_for_the_last(&all[i]);
  usleep(200000);
  for (int i = 0; i < ROUNDS; i++) {
    words += atomic_load(&all[i].words);
    wrong += atomic_load(&all[i].over) != 1 || atomic_load(&all[i].late) != 0;
  }
  if (wrong != 0 || words < ROUNDS) {
    fprintf(stderr, "%d of %d weren't over with their last call (%d words)\n", wrong, ROUNDS, words);
    return 1;
  }

  struct given slow = {0};
  void *one = yapp_speech_begin("made-up-slow", RATE, &slow, said);
  for (int i = 0; i < 5 * RATE / PIECE; i++) yapp_speech_hear(one, sound, PIECE);
  yapp_speech_finish(one);
  waits_for_the_last(&slow);
  yapp_speech_drop(one);
  if (atomic_load(&slow.last) != 2 * RATE) {
    fprintf(stderr, "%d samples waited, not two seconds of them\n", atomic_load(&slow.last));
    return 1;
  }
  printf("speech library: %d thrown away in the middle of a word, each over with its last call\n", ROUNDS);
  return 0;
}
