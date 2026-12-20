// Persistent, filename-only Windows Search or direct filesystem reader.
// Compile with the Windows .NET Framework compiler. Both use the same pipe.
using System;
using System.Collections.Generic;
using System.Data.OleDb;
using System.IO;
using System.Text;
using System.Text.RegularExpressions;

internal static class WindowsReader
{
    static IEnumerable<string> Indexed(OleDbConnection db, string root, string term, bool prefix)
    {
        string scope = "file:" + root.Replace('\\', '/').Replace("'", "''");
        string filter = prefix
            ? "CONTAINS(System.FileName, '\"" + term + "*\"')"
            : "System.FileName LIKE '%" + term + "%'";
        string sql = "SELECT TOP 101 System.ItemPathDisplay FROM SystemIndex " +
            "WHERE SCOPE = '" + scope + "' AND " + filter;
        using (var command = new OleDbCommand(sql, db))
        using (var rows = command.ExecuteReader())
            while (rows.Read())
                yield return rows.GetString(0);
    }

    static int Main(string[] args)
    {
        Console.OutputEncoding = new UTF8Encoding(false);
        if (args.Length != 2 || !Regex.IsMatch(args[0], "^(index|prefix|walk)$")) return 2;
        string folder = Path.GetFullPath(args[1]);
        using (var connection = new OleDbConnection(
            "Provider=Search.CollatorDSO.1;Extended Properties='Application=Windows';"))
        {
            if (args[0] != "walk") connection.Open();
            string term;
            while ((term = Console.ReadLine()) != null)
            {
                if (!Regex.IsMatch(term, "^[a-z0-9]+$")) return 2;
                var paths = args[0] != "walk"
                    ? Indexed(connection, folder, term, args[0] == "prefix")
                    : Directory.EnumerateFiles(folder, "*" + term + "*", SearchOption.AllDirectories);
                Console.WriteLine(String.Join("\0", paths));
            }
        }
        return 0;
    }
}
