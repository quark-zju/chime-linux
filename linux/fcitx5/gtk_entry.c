// Isolated GTK client. Only the text actually committed by the IME is printed.
#include <gtk/gtk.h>
#include <stdio.h>

static void changed(GtkEditable *entry, gpointer data) {
    (void)data;
    printf("%s\n", gtk_entry_get_text(GTK_ENTRY(entry)));
    fflush(stdout);
}

int main(int argc, char **argv) {
    gtk_init(&argc, &argv);
    GtkWidget *window = gtk_window_new(GTK_WINDOW_TOPLEVEL);
    gtk_window_set_title(GTK_WINDOW(window), "Chime GTK probe");
    GtkWidget *entry = gtk_entry_new();
    gtk_container_add(GTK_CONTAINER(window), entry);
    g_signal_connect(entry, "changed", G_CALLBACK(changed), NULL);
    g_signal_connect(window, "destroy", G_CALLBACK(gtk_main_quit), NULL);
    gtk_widget_show_all(window);
    gtk_widget_grab_focus(entry);
    g_printerr("GTK display %s\n",
               G_OBJECT_TYPE_NAME(gdk_display_get_default()));
    gtk_main();
    return 0;
}
