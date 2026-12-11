/* Select the port's ASCII functions instead of host locale-table macros. */
#include <ctype.h>
#undef isspace
#undef isprint
#undef isdigit
#undef isalpha
#undef isalnum
