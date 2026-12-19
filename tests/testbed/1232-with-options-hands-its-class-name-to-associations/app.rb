class Post
  with_options class_name: 'Post', optional: true do
    belongs_to :thread, foreign_key: 'in_reply_to_id'
    belongs_to :reblog
    belongs_to :author, class_name: 'Writer'
  end

  with_options dependent: :destroy do
    belongs_to :writer
  end

  def reblog?
    !reblog.nil?
  end

  def check
    thread&.reblog?
    reblog.reblog?
    author.sign
    writer.sign
  end
end

class Writer
  def sign; end
end
