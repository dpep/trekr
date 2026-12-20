class Post
  with_options class_name: 'Status' do
    belongs_to :subject, polymorphic: true
    belongs_to :origin, class_name: name_for(:origin)
    belongs_to :reblog
  end

  def check
    subject.reblog?
    origin.reblog?
    reblog.reblog?
  end
end

class Status
  def reblog?; end
end
