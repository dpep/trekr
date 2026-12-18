class User
  def go
    Plain.new.title
    Plain.kind
    Article.kind
    Outer::Box.new.title
    Note.new.title
    Post.new.title
  end
end
