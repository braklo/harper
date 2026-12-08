// harper-sonnet-check: is the installed Sonnet plugin still loadable?
//
// Sonnet loads its plugins quietly: when a KDE Frameworks update changes the
// private interface the plugin is built against, the plugin fails with an
// undefined symbol and Sonnet falls back to Hunspell without a word. This
// program loads the plugin the same way (kf6/sonnet/sonnet_harper from
// QT_PLUGIN_PATH, or the path given) and reports the result. With --notify it
// also shows a desktop notification on failure; run it at login to notice
// such an update.
//
// Usage: harper-sonnet-check [--notify] [path/to/sonnet_harper.so]
// Exit code: 0 loads, 1 does not load, 2 not installed.
// SPDX-License-Identifier: Apache-2.0
#include <QCoreApplication>
#include <QPluginLoader>
#include <QProcess>
#include <cstdio>

int main(int argc, char **argv)
{
    QCoreApplication app(argc, argv);
    bool notify = false;
    QString path = QStringLiteral("kf6/sonnet/sonnet_harper");
    for (const QString &arg : app.arguments().mid(1)) {
        if (arg == QLatin1String("--notify")) {
            notify = true;
        } else {
            path = arg;
        }
    }

    QPluginLoader loader(path);
    if (loader.fileName().isEmpty()) {
        std::printf("not installed: %s not found in the Qt plugin path\n", qPrintable(path));
        return 2;
    }
    const QString iid = loader.metaData().value(QLatin1String("IID")).toString();
    QObject *instance = loader.instance();
    if (instance && iid == QLatin1String("org.kde.sonnet.Client")) {
        std::printf("OK: %s loads\n", qPrintable(loader.fileName()));
        return 0;
    }

    const QString why = instance ? QStringLiteral("not a Sonnet plugin (IID %1)").arg(iid) : loader.errorString();
    std::printf("FAILED: %s does not load: %s\n", qPrintable(loader.fileName()), qPrintable(why));
    if (notify) {
        QProcess::startDetached(QStringLiteral("notify-send"),
                                {QStringLiteral("--app-name=Harper"),
                                 QStringLiteral("--icon=tools-check-spelling"),
                                 QStringLiteral("Harper spell checking is off"),
                                 QStringLiteral("The Sonnet plugin no longer loads, so KDE applications use Hunspell. "
                                                "This usually follows a KDE Frameworks update: rebuild harper-sonnet. ")
                                     + why});
    }
    return 1;
}
