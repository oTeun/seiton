import TV


test = TV.Show(input("Show: "))
for episode in test.episodes:
    print(f'{episode["#"]} - {episode["title"]}')
