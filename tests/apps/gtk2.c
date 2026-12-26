/* A window of GTK 2 with a menu and a field. It writes what is chosen, what is entered, and what is in
   the field after each change. */
#include <gtk/gtk.h>

static void chosen(GtkMenuItem *item, gpointer name) { g_print("chosen %s\n", (char *)name); }

static void entered(GtkEntry *entry, gpointer unused) { g_print("entered %s\n", gtk_entry_get_text(entry)); }

static void changed(GtkEntry *entry, gpointer unused) { g_print("text %s\n", gtk_entry_get_text(entry)); }

static GtkWidget *item(GtkWidget *menu, const char *name) {
    GtkWidget *item = gtk_menu_item_new_with_label(name);
    g_signal_connect(item, "activate", G_CALLBACK(chosen), (gpointer)name);
    gtk_menu_shell_append(GTK_MENU_SHELL(menu), item);
    return item;
}

int main(int count, char **arguments) {
    gtk_init(&count, &arguments);
    setvbuf(stdout, NULL, _IOLBF, 0);
    GtkWidget *window = gtk_window_new(GTK_WINDOW_TOPLEVEL), *box = gtk_vbox_new(FALSE, 0);
    gtk_window_set_title(GTK_WINDOW(window), "ready");
    gtk_window_set_default_size(GTK_WINDOW(window), 420, 260);
    g_signal_connect(window, "destroy", G_CALLBACK(gtk_main_quit), NULL);
    GtkWidget *bar = gtk_menu_bar_new(), *file = gtk_menu_item_new_with_label("File"), *menu = gtk_menu_new();
    item(menu, "first");
    item(menu, "second");
    GtkWidget *more = item(menu, "more"), *deeper = gtk_menu_new();
    item(deeper, "deep");
    gtk_menu_item_set_submenu(GTK_MENU_ITEM(more), deeper);
    gtk_menu_item_set_submenu(GTK_MENU_ITEM(file), menu);
    gtk_menu_shell_append(GTK_MENU_SHELL(bar), file);
    GtkWidget *entry = gtk_entry_new();
    g_signal_connect(entry, "activate", G_CALLBACK(entered), NULL);
    g_signal_connect(entry, "changed", G_CALLBACK(changed), NULL);
    gtk_box_pack_start(GTK_BOX(box), bar, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(box), entry, FALSE, FALSE, 0);
    gtk_container_add(GTK_CONTAINER(window), box);
    gtk_widget_grab_focus(entry);
    gtk_widget_show_all(window);
    gtk_main();
    return 0;
}
