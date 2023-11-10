import os

# Getting the current work directory (cwd)
thisdir = os.getcwd()

# r=root, d=directories, f = files

series = []

for r, d, f in os.walk("E:/MEDIA/TV/"):
    for file in f:
        if file.split(".")[-1] in ["mkv", "mp4"]:
            folders = r.replace("\\", "/").split("/")
            print(folders)
            for folder in folders:
                if "[seiton] " in folder:
                    seriesname = folder.replace("[seiton] ", "")
                    if seriesname not in series:
                        series.append(seriesname)
            # print(os.path.join(r, file))

print(series)
