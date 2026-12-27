using System.Windows;

namespace VelZipGUI;

public partial class App : Application
{
    private bool _handlingException = false;

    private void Application_Startup(object sender, StartupEventArgs e)
    {
        LocalizationService.Current.Initialize();

        TaskScheduler.UnobservedTaskException += (_, taskExArgs) =>
        {
            taskExArgs.SetObserved();
        };

        DispatcherUnhandledException += (_, exArgs) =>
        {
            if (_handlingException || Dispatcher.HasShutdownStarted)
            {
                exArgs.Handled = false;
                return;
            }
            _handlingException = true;
            try
            {
                ThemedDialog.ShowError(Current?.MainWindow, LocalizationService.T("msg.app_error"), exArgs.Exception.Message);
                exArgs.Handled = true;
            }
            catch
            {
                exArgs.Handled = false;
            }
            finally
            {
                _handlingException = false;
            }
        };

        string? initialPath = null;
        string? initialAction = null;
        if (e.Args.Length >= 2 && (e.Args[0] == "--add" || e.Args[0] == "--extract"))
        {
            initialAction = e.Args[0];
            initialPath = e.Args[1];
        }
        else if (e.Args.Length > 0)
        {
            initialPath = e.Args[0];
        }

        var win = new MainWindow(initialPath, initialAction);
        win.Show();
    }
}
