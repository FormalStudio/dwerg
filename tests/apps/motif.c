/* An editor of Motif with a menu. It writes what is chosen. */
#include <Xm/CascadeB.h>
#include <Xm/MainW.h>
#include <Xm/PushB.h>
#include <Xm/RowColumn.h>
#include <Xm/Text.h>
#include <stdio.h>

static void chosen(Widget item, XtPointer name, XtPointer unused) { printf("chosen %s\n", (char *)name); }

static void add(Widget menu, char *name) {
    Widget item = XtVaCreateManagedWidget(name, xmPushButtonWidgetClass, menu, NULL);
    XtAddCallback(item, XmNactivateCallback, chosen, name);
}

int main(int count, char **arguments) {
    XtAppContext app;
    setvbuf(stdout, NULL, _IOLBF, 0);
    Widget shell = XtVaAppInitialize(&app, "Motif", NULL, 0, &count, arguments, NULL, XmNtitle, "ready", XmNwidth, 420,
                                     XmNheight, 260, NULL);
    Widget window = XmCreateMainWindow(shell, "window", NULL, 0), bar = XmCreateMenuBar(window, "bar", NULL, 0);
    Widget menu = XmCreatePulldownMenu(bar, "menu", NULL, 0);
    add(menu, "first");
    add(menu, "second");
    add(menu, "a third one that is longer");
    XtVaCreateManagedWidget("File", xmCascadeButtonWidgetClass, bar, XmNsubMenuId, menu, NULL);
    Arg of_text[] = {{XmNeditMode, XmMULTI_LINE_EDIT}};
    Widget text = XmCreateScrolledText(window, "text", of_text, 1);
    XtManageChild(text);
    XtManageChild(bar);
    XtManageChild(window);
    XtRealizeWidget(shell);
    XmProcessTraversal(text, XmTRAVERSE_CURRENT);
    XtAppMainLoop(app);
}
