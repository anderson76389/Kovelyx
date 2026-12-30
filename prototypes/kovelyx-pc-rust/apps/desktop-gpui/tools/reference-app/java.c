#include <stdbool.h>
extern int JLI_Launch(int, char **, int, const char **, int, const char **, const char *,const char *,const char *,const char *,bool,bool,bool,int);
int main(int argc,char **argv){return JLI_Launch(argc,argv,0,0,0,0,"25.0.5.1","25","java","java",false,true,false,0);}
