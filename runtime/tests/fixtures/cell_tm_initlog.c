/* A root program (no base) whose init logs "tm-init" through zorn_log_str. */
#define TM_STEP TM_STEP_PLAIN
#define TM_IR IR_TM_INITLOG
#define TM_BASE NULL
#define TM_INIT_LOG 1
#include "cell_tm_counter.h"
